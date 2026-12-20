//! Line-oriented JSON-RPC and TSV stdio bridge driving `halfcutd` over `halfcut-ipc`.

use std::io::{self, BufRead, Write};

use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, WireImeView, default_endpoint};

use crate::keysym::{KeyAction, translate_keysym_with_composing};

const LINUX_BRIDGE_CLIENT_ID: u32 = 0x4c4e_5831;

pub trait BridgeBackend {
    fn call(&mut self, req: &IpcRequest) -> io::Result<IpcResponse>;
}

pub struct IpcBridgeBackend {
    client: IpcClient,
}

impl IpcBridgeBackend {
    pub fn new(client: IpcClient) -> Self {
        Self { client }
    }

    pub fn connect(endpoint: &str) -> io::Result<Self> {
        Ok(Self {
            client: IpcClient::connect(endpoint)?,
        })
    }

    pub fn connect_default() -> io::Result<Self> {
        Self::connect(&default_endpoint())
    }
}

impl BridgeBackend for IpcBridgeBackend {
    fn call(&mut self, req: &IpcRequest) -> io::Result<IpcResponse> {
        self.client.call(req).map_err(io::Error::other)
    }
}

pub struct LinuxStdioBridge<B: BridgeBackend> {
    backend: B,
    active: bool,
    last_view: WireImeView,
}

impl LinuxStdioBridge<IpcBridgeBackend> {
    pub fn connect(endpoint: &str) -> io::Result<Self> {
        Ok(Self::new(IpcBridgeBackend::connect(endpoint)?))
    }

    pub fn connect_default() -> io::Result<Self> {
        Ok(Self::new(IpcBridgeBackend::connect_default()?))
    }
}

impl<B: BridgeBackend> LinuxStdioBridge<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            active: true,
            last_view: WireImeView::default(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    pub fn process_line(&mut self, line: &str) -> String {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return error_json(None, "empty request");
        }

        if trimmed.starts_with('{') {
            self.process_json_line(trimmed)
        } else {
            self.process_tsv_line(trimmed)
        }
    }

    pub fn run_stdio(&mut self) -> io::Result<()> {
        let stdin = io::stdin();
        let stdout = io::stdout();
        let mut out = stdout.lock();

        for line in stdin.lock().lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let resp = self.process_line(&line);
            writeln!(out, "{resp}")?;
            out.flush()?;
        }

        Ok(())
    }

    fn process_json_line(&mut self, line: &str) -> String {
        let id = extract_json_raw(line, "id");
        let Some(method) = extract_json_string(line, "method") else {
            return error_json(id.as_deref(), "missing method");
        };

        match method.as_str() {
            "ping" => self.handle_ping(id.as_deref()),
            "toggle" => self.handle_toggle(id.as_deref()),
            "reset" => self.handle_reset(id.as_deref()),
            "state" => self.handle_state(id.as_deref()),
            "key" => {
                let Some(keysym) = extract_json_u32(line, "keysym") else {
                    return error_json(id.as_deref(), "missing or invalid keysym");
                };
                let modifiers = extract_json_u32(line, "modifiers").unwrap_or(0);
                self.handle_key(id.as_deref(), keysym, modifiers)
            }
            other => error_json(id.as_deref(), &format!("unknown method: {other}")),
        }
    }

    fn process_tsv_line(&mut self, line: &str) -> String {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts[0].to_ascii_uppercase().as_str() {
            "PING" => self.handle_ping(None),
            "TOGGLE" => self.handle_toggle(None),
            "RESET" => self.handle_reset(None),
            "STATE" => self.handle_state(None),
            "KEY" => {
                if parts.len() < 2 {
                    return error_json(None, "KEY requires keysym");
                }
                let Some(keysym) = parse_u32_auto(parts[1]) else {
                    return error_json(None, "invalid keysym");
                };
                let modifiers = if parts.len() >= 3 {
                    match parse_u32_auto(parts[2]) {
                        Some(m) => m,
                        None => return error_json(None, "invalid modifiers"),
                    }
                } else {
                    0
                };
                self.handle_key(None, keysym, modifiers)
            }
            other => error_json(None, &format!("unknown command: {other}")),
        }
    }

    fn handle_ping(&mut self, id: Option<&str>) -> String {
        match self.backend.call(&IpcRequest::Ping) {
            Ok(IpcResponse::Pong) => format_response(id, "pong", self.active, false, "", None, &[]),
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to ping"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_toggle(&mut self, id: Option<&str>) -> String {
        self.active = !self.active;
        if !self.active {
            let _ = self.backend.call(&IpcRequest::ResetPreedit {
                client_id: LINUX_BRIDGE_CLIENT_ID,
            });
            self.last_view = WireImeView::default();
        }
        format_response(id, "toggle", self.active, true, "", None, &[])
    }

    fn handle_reset(&mut self, id: Option<&str>) -> String {
        match self.backend.call(&IpcRequest::ResetPreedit {
            client_id: LINUX_BRIDGE_CLIENT_ID,
        }) {
            Ok(IpcResponse::Ack) => {
                self.last_view = WireImeView::default();
                format_response(id, "reset", self.active, true, "", None, &[])
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to reset"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_state(&mut self, id: Option<&str>) -> String {
        match self.backend.call(&IpcRequest::GetStats) {
            Ok(IpcResponse::Stats { .. }) => format_response(
                id,
                "state",
                self.active,
                false,
                &self.last_view.display_preedit,
                None,
                &self.last_view.candidates,
            ),
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to state"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_key(&mut self, id: Option<&str>, keysym: u32, modifiers: u32) -> String {
        match translate_keysym_with_composing(
            keysym,
            modifiers,
            self.active,
            self.last_view.composing,
        ) {
            KeyAction::ToggleMode => self.handle_toggle(id),
            KeyAction::SetMode(target) => {
                if self.active != target {
                    self.handle_toggle(id)
                } else {
                    format_response(id, "pass", self.active, false, "", None, &[])
                }
            }
            KeyAction::PassThrough => {
                format_response(id, "pass", self.active, false, "", None, &[])
            }
            KeyAction::Forward(wire_key) => match self.backend.call(&IpcRequest::HandleKey {
                client_id: LINUX_BRIDGE_CLIENT_ID,
                key: wire_key,
            }) {
                Ok(IpcResponse::KeyOutcome {
                    pass_through,
                    committed,
                    view,
                }) => {
                    let consumed = !pass_through;
                    let action = if committed.is_some() {
                        "commit"
                    } else if consumed {
                        "handled"
                    } else {
                        "pass"
                    };
                    let preedit = view.display_preedit.clone();
                    let candidates = view.candidates.clone();
                    self.last_view = view;
                    format_response(
                        id,
                        action,
                        self.active,
                        consumed,
                        &preedit,
                        committed.as_deref(),
                        &candidates,
                    )
                }
                Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
                Ok(_) => error_json(id, "unexpected daemon response to key"),
                Err(e) => error_json(id, &e.to_string()),
            },
        }
    }
}

fn format_response(
    id: Option<&str>,
    action: &str,
    active: bool,
    consumed: bool,
    preedit: &str,
    committed: Option<&str>,
    candidates: &[String],
) -> String {
    let id_field = match id {
        Some(raw) => format!("\"id\":{raw},"),
        None => String::new(),
    };
    let committed_json = match committed {
        Some(s) => format!("\"{}\"", json_escape(s)),
        None => "null".to_string(),
    };
    let cands_json = candidates
        .iter()
        .map(|c| format!("\"{}\"", json_escape(c)))
        .collect::<Vec<_>>()
        .join(",");

    format!(
        "{{{id_field}\"ok\":true,\"action\":\"{action}\",\"active\":{active},\
         \"consumed\":{consumed},\"preedit\":\"{preedit}\",\
         \"committed\":{committed_json},\"candidates\":[{cands_json}]}}",
        preedit = json_escape(preedit),
    )
}

fn error_json(id: Option<&str>, message: &str) -> String {
    let id_field = match id {
        Some(raw) => format!("\"id\":{raw},"),
        None => String::new(),
    };
    format!(
        "{{{id_field}\"ok\":false,\"error\":\"{msg}\"}}",
        msg = json_escape(message),
    )
}

fn json_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            other => out.push(other),
        }
    }
    out
}

fn find_key_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let mut pos = 0;
    while let Some(rel) = json[pos..].find(&needle) {
        let after_key = pos + rel + needle.len();
        let rest = json[after_key..].trim_start();
        if let Some(after_colon) = rest.strip_prefix(':') {
            return Some(after_colon.trim_start());
        }
        pos = after_key;
    }
    None
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let val = find_key_value(json, key)?;
    let mut chars = val.chars();
    if chars.next()? != '"' {
        return None;
    }
    let mut out = String::new();
    let mut escaped = false;
    for ch in chars {
        if escaped {
            match ch {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                'n' => out.push('\n'),
                'r' => out.push('\r'),
                't' => out.push('\t'),
                other => out.push(other),
            }
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn extract_json_raw(json: &str, key: &str) -> Option<String> {
    let val = find_key_value(json, key)?;
    if val.starts_with('"') {
        let s = extract_json_string(json, key)?;
        return Some(format!("\"{}\"", json_escape(&s)));
    }
    let end = val
        .find([',', '}', ']', ' ', '\t', '\n', '\r'])
        .unwrap_or(val.len());
    let token = &val[..end];
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

fn extract_json_u32(json: &str, key: &str) -> Option<u32> {
    let val = find_key_value(json, key)?;
    if val.starts_with('"') {
        let s = extract_json_string(json, key)?;
        return parse_u32_auto(&s);
    }
    let end = val
        .find([',', '}', ']', ' ', '\t', '\n', '\r'])
        .unwrap_or(val.len());
    parse_u32_auto(&val[..end])
}

fn parse_u32_auto(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u32>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keysym::{
        CONTROL_MASK, MOD1_MASK, XK_BACKSPACE, XK_ESCAPE, XK_HENKAN, XK_RETURN, XK_SPACE, XK_TAB,
        XK_ZENKAKU_HANKAKU, translate_keysym,
    };
    use halfcut_ipc::WireKey;

    struct MockBackend {
        preedit: String,
        candidates: Vec<String>,
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                preedit: String::new(),
                candidates: Vec::new(),
            }
        }
    }

    impl BridgeBackend for MockBackend {
        fn call(&mut self, req: &IpcRequest) -> io::Result<IpcResponse> {
            match req {
                IpcRequest::Ping => Ok(IpcResponse::Pong),
                IpcRequest::ResetPreedit { .. } => {
                    self.preedit.clear();
                    self.candidates.clear();
                    Ok(IpcResponse::Ack)
                }
                IpcRequest::GetStats => Ok(IpcResponse::Stats {
                    state_bytes: 1024,
                    committed_clauses: 0,
                    zbt_updates: 0,
                    last_latency_us: 10,
                }),
                IpcRequest::HandleKey {
                    key: WireKey::Char(c),
                    ..
                } => {
                    self.preedit.push(*c);
                    Ok(IpcResponse::KeyOutcome {
                        pass_through: false,
                        committed: None,
                        view: WireImeView {
                            composing: true,
                            selecting: false,
                            raw_preedit: self.preedit.clone(),
                            display_preedit: self.preedit.clone(),
                            candidates: self.candidates.clone(),
                            selected_idx: 0,
                        },
                    })
                }
                IpcRequest::HandleKey {
                    key: WireKey::Space,
                    ..
                } => {
                    self.candidates = vec!["変換".to_string(), self.preedit.clone()];
                    Ok(IpcResponse::KeyOutcome {
                        pass_through: false,
                        committed: None,
                        view: WireImeView {
                            composing: true,
                            selecting: true,
                            raw_preedit: self.preedit.clone(),
                            display_preedit: self.preedit.clone(),
                            candidates: self.candidates.clone(),
                            selected_idx: 0,
                        },
                    })
                }
                IpcRequest::HandleKey {
                    key: WireKey::Enter,
                    ..
                } => {
                    let chosen = self
                        .candidates
                        .first()
                        .cloned()
                        .unwrap_or_else(|| self.preedit.clone());
                    self.preedit.clear();
                    self.candidates.clear();
                    Ok(IpcResponse::KeyOutcome {
                        pass_through: false,
                        committed: Some(chosen),
                        view: WireImeView::default(),
                    })
                }
                _ => Ok(IpcResponse::Ack),
            }
        }
    }

    #[test]
    fn keysym_mapping_covers_editing_ascii_modifiers_and_toggles() {
        assert_eq!(
            translate_keysym(XK_BACKSPACE, 0, true),
            KeyAction::Forward(WireKey::Backspace)
        );
        assert_eq!(
            translate_keysym(XK_TAB, 0, true),
            KeyAction::Forward(WireKey::Tab)
        );
        assert_eq!(
            translate_keysym(XK_RETURN, 0, true),
            KeyAction::Forward(WireKey::Enter)
        );
        assert_eq!(
            translate_keysym(XK_ESCAPE, 0, true),
            KeyAction::Forward(WireKey::Escape)
        );
        assert_eq!(
            translate_keysym(XK_SPACE, 0, true),
            KeyAction::Forward(WireKey::Space)
        );
        assert_eq!(
            translate_keysym(b'c' as u32, CONTROL_MASK, true),
            KeyAction::PassThrough
        );
        assert_eq!(
            translate_keysym(b'x' as u32, MOD1_MASK, true),
            KeyAction::PassThrough
        );
        assert_eq!(
            translate_keysym(XK_ZENKAKU_HANKAKU, 0, false),
            KeyAction::ToggleMode
        );
        assert_eq!(translate_keysym(XK_HENKAN, 0, true), KeyAction::ToggleMode);
    }

    #[test]
    fn json_line_and_tsv_protocol_roundtrip() {
        let mut bridge = LinuxStdioBridge::new(MockBackend::new());
        let ping = bridge.process_line(r#"{"id":1,"method":"ping"}"#);
        assert!(ping.contains(r#""action":"pong""#));
        let k1 = bridge.process_line(r#"{"id":2,"method":"key","keysym":107,"modifiers":0}"#);
        assert!(k1.contains(r#""preedit":"k""#));
        let k2 = bridge.process_line("KEY\t0x0061\t0");
        assert!(k2.contains(r#""preedit":"ka""#));
        let conv =
            bridge.process_line(r#"{"id":3,"method":"key","keysym":"0x0020","modifiers":0}"#);
        assert!(conv.contains(r#""candidates":["変換","ka"]"#));
        let commit = bridge.process_line(r#"{"id":4,"method":"key","keysym":65293,"modifiers":0}"#);
        assert!(commit.contains(r#""committed":"変換""#));
    }

    #[test]
    fn config_generators_include_paths_and_escape_xml() {
        let fcitx = crate::generate_fcitx5_addon_conf("/usr/bin/halfcut", "/run/halfcutd.sock");
        assert!(fcitx.contains("BridgeBinary=/usr/bin/halfcut"));
        let ibus = crate::generate_ibus_component_xml("/opt/a&b/halfcut", "/tmp/h.sock");
        assert!(ibus.contains("/opt/a&amp;b/halfcut --daemon /tmp/h.sock"));
    }
}
