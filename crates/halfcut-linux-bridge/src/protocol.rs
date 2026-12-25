//! Line-oriented JSON-RPC and TSV stdio bridge driving `halfcutd` over `halfcut-ipc`.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use halfcut_ipc::{IpcClient, IpcRequest, IpcResponse, WireImeView, WireSegment, default_endpoint};

use crate::keysym::{KeyAction, translate_keysym_with_state};

const MAX_JSON_DEPTH: usize = 64;
static NEXT_BRIDGE_SEQ: AtomicU64 = AtomicU64::new(1);

fn allocate_client_id() -> u64 {
    let pid = u64::from(std::process::id());
    let seq = NEXT_BRIDGE_SEQ.fetch_add(1, Ordering::Relaxed);
    (pid << 32) | (seq & 0xffff_ffff)
}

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DaemonStats {
    state_bytes: u64,
    committed_clauses: u64,
    zbt_updates: u64,
    last_latency_us: u64,
}

pub struct LinuxStdioBridge<B: BridgeBackend> {
    backend: B,
    active: bool,
    default_client_id: u64,
    client_views: HashMap<u64, WireImeView>,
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
            default_client_id: allocate_client_id(),
            client_views: HashMap::new(),
        }
    }

    pub fn with_client_id(backend: B, default_client_id: u64) -> Self {
        Self {
            backend,
            active: true,
            default_client_id,
            client_views: HashMap::new(),
        }
    }

    pub fn default_client_id(&self) -> u64 {
        self.default_client_id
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

    fn view_for(&self, client_id: u64) -> &WireImeView {
        static EMPTY: WireImeView = WireImeView {
            composing: false,
            selecting: false,
            is_prediction: false,
            raw_preedit: String::new(),
            display_preedit: String::new(),
            caret_pos: 0,
            segments: Vec::new(),
            focused_segment: 0,
            candidates: Vec::new(),
            candidate_annotations: Vec::new(),
            selected_idx: 0,
        };
        self.client_views.get(&client_id).unwrap_or(&EMPTY)
    }

    fn process_json_line(&mut self, line: &str) -> String {
        let parsed = match parse_json(line) {
            Ok(v) => v,
            Err(err) => return error_json(None, &format!("invalid json: {err}")),
        };
        let Some(obj) = parsed.as_object() else {
            return error_json(None, "request must be a json object");
        };

        let id = match extract_id_token(obj) {
            Ok(id) => id,
            Err(err) => return error_json(None, err),
        };

        let Some(method) = get_string(obj, "method") else {
            return error_json(id.as_deref(), "missing or invalid method");
        };

        let client_id = match extract_client_id(obj, self.default_client_id) {
            Ok(cid) => cid,
            Err(err) => return error_json(id.as_deref(), err),
        };

        match method {
            "ping" => self.handle_ping(id.as_deref()),
            "toggle" => self.handle_toggle(id.as_deref(), client_id),
            "reset" => self.handle_reset(id.as_deref(), client_id),
            "state" => self.handle_state(id.as_deref(), client_id),
            "key" => {
                let Some(keysym) = get_u32(obj, "keysym") else {
                    return error_json(id.as_deref(), "missing or invalid keysym");
                };
                let modifiers = match obj_get(obj, "modifiers") {
                    None => 0,
                    Some(v) => match value_to_u32(v) {
                        Some(m) => m,
                        None => return error_json(id.as_deref(), "invalid modifiers"),
                    },
                };
                self.handle_key(id.as_deref(), client_id, keysym, modifiers)
            }
            "reconvert" => {
                let Some(surface) = get_string(obj, "surface") else {
                    return error_json(id.as_deref(), "missing or invalid surface");
                };
                self.handle_reconvert(id.as_deref(), client_id, surface)
            }
            "surrounding" => {
                let Some(before) = get_string(obj, "before") else {
                    return error_json(id.as_deref(), "missing or invalid before");
                };
                let after = match obj_get(obj, "after") {
                    None => "",
                    Some(v) => match v.as_str() {
                        Some(s) => s,
                        None => return error_json(id.as_deref(), "invalid after"),
                    },
                };
                self.handle_surrounding(id.as_deref(), client_id, before, after)
            }
            "incognito" => {
                let Some(enabled) = get_bool(obj, "enabled") else {
                    return error_json(id.as_deref(), "missing or invalid enabled");
                };
                self.handle_incognito(id.as_deref(), client_id, enabled)
            }
            "delete_history" => {
                let Some(reading) = get_string(obj, "reading") else {
                    return error_json(id.as_deref(), "missing or invalid reading");
                };
                let Some(surface) = get_string(obj, "surface") else {
                    return error_json(id.as_deref(), "missing or invalid surface");
                };
                self.handle_delete_history(id.as_deref(), client_id, reading, surface)
            }
            other => error_json(id.as_deref(), &format!("unknown method: {other}")),
        }
    }

    fn process_tsv_line(&mut self, line: &str) -> String {
        let parts: Vec<&str> = line.split('\t').collect();
        let default_cid = self.default_client_id;
        match parts[0].to_ascii_uppercase().as_str() {
            "PING" => self.handle_ping(None),
            "TOGGLE" => self.handle_toggle(None, default_cid),
            "RESET" => self.handle_reset(None, default_cid),
            "STATE" => self.handle_state(None, default_cid),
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
                let client_id = if parts.len() >= 4 {
                    match parse_u64_auto(parts[3]) {
                        Some(c) => c,
                        None => return error_json(None, "invalid client_id"),
                    }
                } else {
                    default_cid
                };
                self.handle_key(None, client_id, keysym, modifiers)
            }
            other => error_json(None, &format!("unknown command: {other}")),
        }
    }

    fn handle_ping(&mut self, id: Option<&str>) -> String {
        let empty = WireImeView::default();
        match self.backend.call(&IpcRequest::Ping) {
            Ok(IpcResponse::Pong) => {
                format_response(id, "pong", self.active, false, None, &empty, None)
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to ping"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_toggle(&mut self, id: Option<&str>, client_id: u64) -> String {
        self.active = !self.active;
        if !self.active {
            let _ = self.backend.call(&IpcRequest::ResetPreedit { client_id });
            self.client_views.remove(&client_id);
        }
        let empty = WireImeView::default();
        format_response(id, "toggle", self.active, true, None, &empty, None)
    }

    fn handle_reset(&mut self, id: Option<&str>, client_id: u64) -> String {
        match self.backend.call(&IpcRequest::ResetPreedit { client_id }) {
            Ok(IpcResponse::Ack) => {
                self.client_views.remove(&client_id);
                let empty = WireImeView::default();
                format_response(id, "reset", self.active, true, None, &empty, None)
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to reset"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_state(&mut self, id: Option<&str>, client_id: u64) -> String {
        match self.backend.call(&IpcRequest::GetStats) {
            Ok(IpcResponse::Stats {
                state_bytes,
                committed_clauses,
                zbt_updates,
                last_latency_us,
            }) => {
                let stats = DaemonStats {
                    state_bytes,
                    committed_clauses,
                    zbt_updates,
                    last_latency_us,
                };
                let view = self.view_for(client_id).clone();
                format_response(id, "state", self.active, false, None, &view, Some(stats))
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to state"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_reconvert(&mut self, id: Option<&str>, client_id: u64, surface: &str) -> String {
        match self.backend.call(&IpcRequest::Reconvert {
            client_id,
            surface: surface.to_string(),
        }) {
            Ok(IpcResponse::KeyOutcome {
                pass_through,
                committed,
                view,
            }) => {
                let consumed = !pass_through;
                self.client_views.insert(client_id, view.clone());
                format_response(
                    id,
                    "reconvert",
                    self.active,
                    consumed,
                    committed.as_deref(),
                    &view,
                    None,
                )
            }
            Ok(IpcResponse::Ack) => {
                let view = self.view_for(client_id).clone();
                format_response(id, "reconvert", self.active, true, None, &view, None)
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to reconvert"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_surrounding(
        &mut self,
        id: Option<&str>,
        client_id: u64,
        before: &str,
        after: &str,
    ) -> String {
        match self.backend.call(&IpcRequest::SetSurroundingText {
            client_id,
            before: before.to_string(),
            after: after.to_string(),
        }) {
            Ok(IpcResponse::Ack) => {
                let view = self.view_for(client_id).clone();
                format_response(id, "surrounding", self.active, true, None, &view, None)
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to surrounding"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_incognito(&mut self, id: Option<&str>, client_id: u64, enabled: bool) -> String {
        match self.backend.call(&IpcRequest::SetClientIncognito {
            client_id,
            incognito: enabled,
        }) {
            Ok(IpcResponse::Ack) => {
                let view = self.view_for(client_id).clone();
                format_response(id, "incognito", self.active, true, None, &view, None)
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to incognito"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_delete_history(
        &mut self,
        id: Option<&str>,
        client_id: u64,
        reading: &str,
        surface: &str,
    ) -> String {
        match self.backend.call(&IpcRequest::DeleteCandidateHistory {
            reading: reading.to_string(),
            surface: surface.to_string(),
        }) {
            Ok(IpcResponse::Ack) => {
                let view = self.view_for(client_id).clone();
                format_response(id, "delete_history", self.active, true, None, &view, None)
            }
            Ok(IpcResponse::Error(msg)) => error_json(id, &msg),
            Ok(_) => error_json(id, "unexpected daemon response to delete_history"),
            Err(e) => error_json(id, &e.to_string()),
        }
    }

    fn handle_key(
        &mut self,
        id: Option<&str>,
        client_id: u64,
        keysym: u32,
        modifiers: u32,
    ) -> String {
        let (composing, selecting) = {
            let v = self.view_for(client_id);
            (v.composing, v.selecting)
        };

        match translate_keysym_with_state(keysym, modifiers, self.active, composing, selecting) {
            KeyAction::ToggleMode => self.handle_toggle(id, client_id),
            KeyAction::SetMode(target) => {
                if self.active != target {
                    self.handle_toggle(id, client_id)
                } else {
                    let empty = WireImeView::default();
                    format_response(id, "pass", self.active, false, None, &empty, None)
                }
            }
            KeyAction::PassThrough => {
                let view = self.view_for(client_id).clone();
                format_response(id, "pass", self.active, false, None, &view, None)
            }
            KeyAction::Forward(wire_key) => match self.backend.call(&IpcRequest::HandleKey {
                client_id,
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
                    self.client_views.insert(client_id, view.clone());
                    format_response(
                        id,
                        action,
                        self.active,
                        consumed,
                        committed.as_deref(),
                        &view,
                        None,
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
    committed: Option<&str>,
    view: &WireImeView,
    stats: Option<DaemonStats>,
) -> String {
    let id_field = match id {
        Some(raw) => format!("\"id\":{raw},"),
        None => String::new(),
    };
    let committed_json = match committed {
        Some(s) => format!("\"{}\"", json_escape(s)),
        None => "null".to_string(),
    };
    let cands_json = format_string_array(&view.candidates);
    let annotations_json = format_string_array(&view.candidate_annotations);
    let segments_json = format_segments(&view.segments);
    let stats_field = match stats {
        Some(s) => format!(
            ",\"stats\":{{\"state_bytes\":{},\"committed_clauses\":{},\"zbt_updates\":{},\"last_latency_us\":{}}}",
            s.state_bytes, s.committed_clauses, s.zbt_updates, s.last_latency_us
        ),
        None => String::new(),
    };

    format!(
        "{{{id_field}\"ok\":true,\"action\":\"{action}\",\"active\":{active},\
         \"consumed\":{consumed},\"composing\":{composing},\"selecting\":{selecting},\
         \"is_prediction\":{is_prediction},\"raw_preedit\":\"{raw_preedit}\",\
         \"preedit\":\"{preedit}\",\"caret_pos\":{caret_pos},\
         \"segments\":[{segments_json}],\"focused_segment\":{focused_segment},\
         \"committed\":{committed_json},\"candidates\":[{cands_json}],\
         \"candidate_annotations\":[{annotations_json}],\"selected_idx\":{selected_idx}{stats_field}}}",
        action = json_escape(action),
        composing = view.composing,
        selecting = view.selecting,
        is_prediction = view.is_prediction,
        raw_preedit = json_escape(&view.raw_preedit),
        preedit = json_escape(&view.display_preedit),
        caret_pos = view.caret_pos,
        focused_segment = view.focused_segment,
        selected_idx = view.selected_idx,
    )
}

fn format_string_array(items: &[String]) -> String {
    items
        .iter()
        .map(|s| format!("\"{}\"", json_escape(s)))
        .collect::<Vec<_>>()
        .join(",")
}

fn format_segments(segments: &[WireSegment]) -> String {
    segments
        .iter()
        .map(|seg| {
            format!(
                "{{\"display\":\"{}\",\"reading\":\"{}\"}}",
                json_escape(&seg.display),
                json_escape(&seg.reading)
            )
        })
        .collect::<Vec<_>>()
        .join(",")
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
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            other => out.push(other),
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Zero-dependency recursive-descent RFC 8259 JSON parser
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            JsonValue::Object(entries) => Some(entries),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            JsonValue::String(s) => Some(s),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            JsonValue::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, &'static str> {
        if depth > MAX_JSON_DEPTH {
            return Err("nesting too deep");
        }
        self.skip_ws();
        match self.peek().ok_or("unexpected end of input")? {
            b'{' => self.parse_object(depth + 1),
            b'[' => self.parse_array(depth + 1),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.parse_literal(b"true", JsonValue::Bool(true)),
            b'f' => self.parse_literal(b"false", JsonValue::Bool(false)),
            b'n' => self.parse_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number().map(JsonValue::Number),
            _ => Err("unexpected token"),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, &'static str> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err("invalid literal")
        }
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, &'static str> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err("expected string key");
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err("expected ':'");
            }
            self.pos += 1;
            let val = self.parse_value(depth)?;
            entries.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(entries));
                }
                _ => return Err("expected ',' or '}'"),
            }
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, &'static str> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let val = self.parse_value(depth)?;
            items.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err("expected ',' or ']'"),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, &'static str> {
        self.pos += 1; // '"'
        let mut out = String::new();
        let mut chunk_start = self.pos;

        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                out.push_str(&self.input[chunk_start..self.pos]);
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                out.push_str(&self.input[chunk_start..self.pos]);
                self.pos += 1;
                let esc = *self.bytes.get(self.pos).ok_or("unterminated escape")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code_unit = self.parse_hex4()?;
                        let ch = if (0xd800..=0xdbff).contains(&code_unit) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("unpaired high surrogate");
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xdc00..=0xdfff).contains(&low) {
                                return Err("invalid low surrogate");
                            }
                            let scalar = 0x1_0000u32
                                + ((u32::from(code_unit) - 0xd800) << 10)
                                + (u32::from(low) - 0xdc00);
                            char::from_u32(scalar).ok_or("invalid unicode scalar")?
                        } else if (0xdc00..=0xdfff).contains(&code_unit) {
                            return Err("unpaired low surrogate");
                        } else {
                            char::from_u32(u32::from(code_unit)).ok_or("invalid unicode scalar")?
                        };
                        out.push(ch);
                    }
                    _ => return Err("invalid escape sequence"),
                }
                chunk_start = self.pos;
            } else if b < 0x20 {
                return Err("unescaped control character");
            } else {
                self.pos += 1;
            }
        }
        Err("unterminated string")
    }

    fn parse_hex4(&mut self) -> Result<u16, &'static str> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or("truncated \\u escape")?;
        let mut val: u16 = 0;
        for &b in slice {
            let digit = match b {
                b'0'..=b'9' => u16::from(b - b'0'),
                b'a'..=b'f' => u16::from(b - b'a') + 10,
                b'A'..=b'F' => u16::from(b - b'A') + 10,
                _ => return Err("invalid hex digit in \\u escape"),
            };
            val = (val << 4) | digit;
        }
        self.pos += 4;
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<String, &'static str> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                self.pos += 1;
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err("invalid number"),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("invalid fraction");
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err("invalid exponent");
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        Ok(self.input[start..self.pos].to_string())
    }
}

fn parse_json(input: &str) -> Result<JsonValue, &'static str> {
    let mut parser = JsonParser::new(input);
    let val = parser.parse_value(0)?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err("trailing characters");
    }
    Ok(val)
}

fn obj_get<'a>(obj: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    obj.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

fn get_string<'a>(obj: &'a [(String, JsonValue)], key: &str) -> Option<&'a str> {
    obj_get(obj, key)?.as_str()
}

fn get_bool(obj: &[(String, JsonValue)], key: &str) -> Option<bool> {
    obj_get(obj, key)?.as_bool()
}

fn get_u32(obj: &[(String, JsonValue)], key: &str) -> Option<u32> {
    value_to_u32(obj_get(obj, key)?)
}

fn value_to_u32(val: &JsonValue) -> Option<u32> {
    match val {
        JsonValue::Number(raw) => raw.parse::<u32>().ok(),
        JsonValue::String(s) => parse_u32_auto(s),
        _ => None,
    }
}

fn value_to_u64(val: &JsonValue) -> Option<u64> {
    match val {
        JsonValue::Number(raw) => raw.parse::<u64>().ok(),
        JsonValue::String(s) => parse_u64_auto(s),
        _ => None,
    }
}

fn extract_id_token(obj: &[(String, JsonValue)]) -> Result<Option<String>, &'static str> {
    match obj_get(obj, "id") {
        None => Ok(None),
        Some(JsonValue::Null) => Ok(Some("null".to_string())),
        Some(JsonValue::Number(raw)) => Ok(Some(raw.clone())),
        Some(JsonValue::String(s)) => Ok(Some(format!("\"{}\"", json_escape(s)))),
        Some(_) => Err("invalid id type"),
    }
}

fn extract_client_id(obj: &[(String, JsonValue)], default_id: u64) -> Result<u64, &'static str> {
    match obj_get(obj, "client_id") {
        None | Some(JsonValue::Null) => Ok(default_id),
        Some(val) => value_to_u64(val).ok_or("invalid client_id"),
    }
}

fn parse_u32_auto(s: &str) -> Option<u32> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u32>().ok()
    }
}

fn parse_u64_auto(s: &str) -> Option<u64> {
    let t = s.trim();
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).ok()
    } else {
        t.parse::<u64>().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keysym::{
        CONTROL_MASK, MOD1_MASK, MOD4_MASK, META_MASK, SHIFT_MASK, SUPER_MASK, XK_BACKSPACE,
        XK_DELETE, XK_DOWN, XK_END, XK_ESCAPE, XK_HENKAN, XK_HOME, XK_KP_0, XK_KP_9, XK_KP_ADD,
        XK_KP_DECIMAL, XK_KP_DIVIDE, XK_KP_ENTER, XK_KP_MULTIPLY, XK_KP_SPACE, XK_KP_SUBTRACT,
        XK_LEFT, XK_PAGE_DOWN, XK_PAGE_UP, XK_RETURN, XK_RIGHT, XK_SPACE, XK_TAB,
        XK_ZENKAKU_HANKAKU, translate_keysym, translate_keysym_with_composing,
        translate_keysym_with_state,
    };
    use halfcut_ipc::WireKey;

    struct MockBackend {
        preedit_by_client: HashMap<u64, String>,
        candidates_by_client: HashMap<u64, Vec<String>>,
        last_client_id: Option<u64>,
        last_surrounding: Option<(u64, String, String)>,
        last_incognito: Option<(u64, bool)>,
        last_deleted: Option<(String, String)>,
        stats: (u64, u64, u64, u64),
    }

    impl MockBackend {
        fn new() -> Self {
            Self {
                preedit_by_client: HashMap::new(),
                candidates_by_client: HashMap::new(),
                last_client_id: None,
                last_surrounding: None,
                last_incognito: None,
                last_deleted: None,
                stats: (2048, 7, 5, 123),
            }
        }
    }

    impl BridgeBackend for MockBackend {
        fn call(&mut self, req: &IpcRequest) -> io::Result<IpcResponse> {
            match req {
                IpcRequest::Ping => Ok(IpcResponse::Pong),
                IpcRequest::ResetPreedit { client_id } => {
                    self.last_client_id = Some(*client_id);
                    self.preedit_by_client.remove(client_id);
                    self.candidates_by_client.remove(client_id);
                    Ok(IpcResponse::Ack)
                }
                IpcRequest::GetStats => Ok(IpcResponse::Stats {
                    state_bytes: self.stats.0,
                    committed_clauses: self.stats.1,
                    zbt_updates: self.stats.2,
                    last_latency_us: self.stats.3,
                }),
                IpcRequest::SetSurroundingText {
                    client_id,
                    before,
                    after,
                } => {
                    self.last_surrounding = Some((*client_id, before.clone(), after.clone()));
                    Ok(IpcResponse::Ack)
                }
                IpcRequest::SetClientIncognito {
                    client_id,
                    incognito,
                } => {
                    self.last_incognito = Some((*client_id, *incognito));
                    Ok(IpcResponse::Ack)
                }
                IpcRequest::DeleteCandidateHistory { reading, surface } => {
                    self.last_deleted = Some((reading.clone(), surface.clone()));
                    Ok(IpcResponse::Ack)
                }
                IpcRequest::Reconvert { client_id, surface } => {
                    self.last_client_id = Some(*client_id);
                    self.preedit_by_client.insert(*client_id, surface.clone());
                    let cands = vec![surface.clone(), "別候補".to_string()];
                    self.candidates_by_client.insert(*client_id, cands.clone());
                    Ok(IpcResponse::KeyOutcome {
                        pass_through: false,
                        committed: None,
                        view: WireImeView {
                            composing: true,
                            selecting: true,
                            is_prediction: false,
                            raw_preedit: surface.clone(),
                            display_preedit: surface.clone(),
                            caret_pos: surface.chars().count() as u32,
                            segments: vec![WireSegment {
                                display: surface.clone(),
                                reading: "よみ".to_string(),
                            }],
                            focused_segment: 0,
                            candidates: cands,
                            candidate_annotations: vec!["名詞".to_string(), "注釈".to_string()],
                            selected_idx: 0,
                        },
                    })
                }
                IpcRequest::HandleKey { client_id, key } => {
                    self.last_client_id = Some(*client_id);
                    match key {
                        WireKey::Char(c) => {
                            let pre = self.preedit_by_client.entry(*client_id).or_default();
                            pre.push(*c);
                            let pre_clone = pre.clone();
                            let cands = self
                                .candidates_by_client
                                .get(client_id)
                                .cloned()
                                .unwrap_or_default();
                            Ok(IpcResponse::KeyOutcome {
                                pass_through: false,
                                committed: None,
                                view: WireImeView {
                                    composing: true,
                                    selecting: false,
                                    is_prediction: true,
                                    raw_preedit: pre_clone.clone(),
                                    display_preedit: pre_clone.clone(),
                                    caret_pos: pre_clone.chars().count() as u32,
                                    segments: vec![WireSegment {
                                        display: pre_clone.clone(),
                                        reading: pre_clone,
                                    }],
                                    focused_segment: 0,
                                    candidates: cands,
                                    candidate_annotations: Vec::new(),
                                    selected_idx: 0,
                                },
                            })
                        }
                        WireKey::Space => {
                            let pre = self
                                .preedit_by_client
                                .get(client_id)
                                .cloned()
                                .unwrap_or_default();
                            let cands = vec!["変換".to_string(), pre.clone()];
                            self.candidates_by_client.insert(*client_id, cands.clone());
                            Ok(IpcResponse::KeyOutcome {
                                pass_through: false,
                                committed: None,
                                view: WireImeView {
                                    composing: true,
                                    selecting: true,
                                    is_prediction: false,
                                    raw_preedit: pre.clone(),
                                    display_preedit: pre.clone(),
                                    caret_pos: pre.chars().count() as u32,
                                    segments: vec![WireSegment {
                                        display: pre.clone(),
                                        reading: pre,
                                    }],
                                    focused_segment: 0,
                                    candidates: cands,
                                    candidate_annotations: vec![
                                        "動詞".to_string(),
                                        "".to_string(),
                                    ],
                                    selected_idx: 1,
                                },
                            })
                        }
                        WireKey::Enter => {
                            let chosen = self
                                .candidates_by_client
                                .remove(client_id)
                                .and_then(|c| c.into_iter().next())
                                .unwrap_or_else(|| {
                                    self.preedit_by_client.remove(client_id).unwrap_or_default()
                                });
                            self.preedit_by_client.remove(client_id);
                            Ok(IpcResponse::KeyOutcome {
                                pass_through: false,
                                committed: Some(chosen),
                                view: WireImeView::default(),
                            })
                        }
                        _ => Ok(IpcResponse::KeyOutcome {
                            pass_through: false,
                            committed: None,
                            view: WireImeView::default(),
                        }),
                    }
                }
                _ => Ok(IpcResponse::Ack),
            }
        }
    }

    #[test]
    fn keysym_mapping_covers_editing_navigation_numpad_kana_and_modifiers() {
        // Basic editing & toggles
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

        // Navigation & Shift+Left/Right
        assert_eq!(
            translate_keysym_with_composing(XK_LEFT, 0, true, true),
            KeyAction::Forward(WireKey::Left)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_RIGHT, 0, true, true),
            KeyAction::Forward(WireKey::Right)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_LEFT, SHIFT_MASK, true, true),
            KeyAction::Forward(WireKey::ShiftLeft)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_RIGHT, SHIFT_MASK, true, true),
            KeyAction::Forward(WireKey::ShiftRight)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_HOME, 0, true, true),
            KeyAction::Forward(WireKey::Home)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_END, 0, true, true),
            KeyAction::Forward(WireKey::End)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_DELETE, 0, true, true),
            KeyAction::Forward(WireKey::Delete)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_PAGE_UP, 0, true, true),
            KeyAction::Forward(WireKey::PageUp)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_PAGE_DOWN, 0, true, true),
            KeyAction::Forward(WireKey::PageDown)
        );

        // Numpad
        assert_eq!(
            translate_keysym_with_composing(XK_KP_0, 0, true, true),
            KeyAction::Forward(WireKey::Char('0'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_9, 0, true, true),
            KeyAction::Forward(WireKey::Char('9'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_MULTIPLY, 0, true, true),
            KeyAction::Forward(WireKey::Char('*'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_ADD, 0, true, true),
            KeyAction::Forward(WireKey::Char('+'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_SUBTRACT, 0, true, true),
            KeyAction::Forward(WireKey::Char('-'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_DECIMAL, 0, true, true),
            KeyAction::Forward(WireKey::Char('.'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_DIVIDE, 0, true, true),
            KeyAction::Forward(WireKey::Char('/'))
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_ENTER, 0, true, true),
            KeyAction::Forward(WireKey::Enter)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_SPACE, 0, true, true),
            KeyAction::Forward(WireKey::Space)
        );
        assert_eq!(
            translate_keysym_with_composing(XK_KP_SPACE, SHIFT_MASK, true, true),
            KeyAction::Forward(WireKey::ShiftSpace)
        );

        // Ctrl combinations
        assert_eq!(
            translate_keysym_with_state(XK_BACKSPACE, CONTROL_MASK, true, false, false),
            KeyAction::Forward(WireKey::UndoCommit)
        );
        assert_eq!(
            translate_keysym_with_state(XK_DELETE, CONTROL_MASK, true, true, true),
            KeyAction::Forward(WireKey::DeleteHistory)
        );
        assert_eq!(
            translate_keysym_with_state(XK_DELETE, CONTROL_MASK, true, true, false),
            KeyAction::PassThrough
        );
        assert_eq!(
            translate_keysym_with_state(XK_DOWN, CONTROL_MASK, true, true, true),
            KeyAction::Forward(WireKey::PartialCommit)
        );
        assert_eq!(
            translate_keysym_with_state(XK_DOWN, CONTROL_MASK, true, true, false),
            KeyAction::PassThrough
        );

        // Super / Meta / Mod4 always PassThrough (even for toggles)
        for mask in [MOD4_MASK, SUPER_MASK, META_MASK] {
            assert_eq!(translate_keysym(XK_SPACE, mask, true), KeyAction::PassThrough);
            assert_eq!(
                translate_keysym(XK_ZENKAKU_HANKAKU, mask, false),
                KeyAction::PassThrough
            );
            assert_eq!(
                translate_keysym(b'a' as u32, mask, true),
                KeyAction::PassThrough
            );
        }

        // JIS Kana & Unicode keysyms
        assert_eq!(
            translate_keysym(0x04c7, 0, true), // XK_kana_NU
            KeyAction::Forward(WireKey::KanaChar('ぬ'))
        );
        assert_eq!(
            translate_keysym(0x04b1, 0, true), // XK_kana_A
            KeyAction::Forward(WireKey::KanaChar('あ'))
        );
        assert_eq!(
            translate_keysym(0x04b0, 0, true), // XK_prolongedsound
            KeyAction::Forward(WireKey::KanaChar('ー'))
        );
        assert_eq!(
            translate_keysym(0x0100_3042, 0, true), // U+3042 'あ'
            KeyAction::Forward(WireKey::KanaChar('あ'))
        );
        assert_eq!(
            translate_keysym(0x0101_f600, 0, true), // U+1F600 😀
            KeyAction::Forward(WireKey::KanaChar('😀'))
        );
        assert_eq!(
            translate_keysym(0x0100_d800, 0, true), // invalid surrogate
            KeyAction::PassThrough
        );
    }

    #[test]
    fn json_parser_handles_escapes_unicode_surrogates_and_nested_objects() {
        let raw = r#"{"id":"req-\"1\"\\","nested":{"method":"fake","arr":[1,2,true,null]},"method":"reconvert","surface":"a\nb\tc\u3042\uD83D\uDE00"}"#;
        let val = parse_json(raw).expect("valid json");
        let obj = val.as_object().unwrap();
        assert_eq!(get_string(obj, "method"), Some("reconvert"));
        assert_eq!(get_string(obj, "surface"), Some("a\nb\tcあ😀"));
        assert_eq!(extract_id_token(obj).unwrap().as_deref(), Some(r#""req-\"1\"\\""#));

        // Reject invalid JSON
        assert!(parse_json(r#"{"method":"ping""#).is_err());
        assert!(parse_json(r#"{"method":"ping",}"#).is_err());
        assert!(parse_json(r#"{"surface":"\uD800"}"#).is_err());
        assert!(parse_json("{\"surface\":\"raw\nnewline\"}").is_err());
        assert!(parse_json(r#"{"id":1} trailing"#).is_err());
        assert!(parse_json(&format!("{}{}", "[".repeat(70), "]".repeat(70))).is_err());
    }

    #[test]
    fn json_line_and_tsv_protocol_roundtrip_and_extended_fields() {
        let mut bridge = LinuxStdioBridge::new(MockBackend::new());
        let ping = bridge.process_line(r#"{"id":1,"method":"ping"}"#);
        assert!(ping.contains(r#""action":"pong""#));

        // Nested fake method must not hijack real method
        let k1 = bridge.process_line(
            r#"{"id":2,"meta":{"keysym":999,"method":"reset"},"method":"key","keysym":107,"modifiers":0}"#,
        );
        assert!(k1.contains(r#""preedit":"k""#));
        assert!(k1.contains(r#""caret_pos":1"#));
        assert!(k1.contains(r#""is_prediction":true"#));
        assert!(k1.contains(r#""segments":[{"display":"k","reading":"k"}]"#));

        let k2 = bridge.process_line("KEY\t0x0061\t0");
        assert!(k2.contains(r#""preedit":"ka""#));

        let conv =
            bridge.process_line(r#"{"id":3,"method":"key","keysym":"0x0020","modifiers":0}"#);
        assert!(conv.contains(r#""candidates":["変換","ka"]"#));
        assert!(conv.contains(r#""candidate_annotations":["動詞",""]"#));
        assert!(conv.contains(r#""selected_idx":1"#));
        assert!(conv.contains(r#""focused_segment":0"#));
        assert!(conv.contains(r#""is_prediction":false"#));

        let state = bridge.process_line(r#"{"id":9,"method":"state"}"#);
        assert!(state.contains(r#""action":"state""#));
        assert!(state.contains(
            r#""stats":{"state_bytes":2048,"committed_clauses":7,"zbt_updates":5,"last_latency_us":123}"#
        ));

        let commit = bridge.process_line(r#"{"id":4,"method":"key","keysym":65293,"modifiers":0}"#);
        assert!(commit.contains(r#""committed":"変換""#));
    }

    #[test]
    fn json_protocol_supports_new_methods_and_multi_client_ids() {
        let mut bridge = LinuxStdioBridge::new(MockBackend::new());
        let other = LinuxStdioBridge::new(MockBackend::new());
        assert_ne!(bridge.default_client_id(), other.default_client_id());

        let r1 = bridge.process_line(
            r#"{"id":"a","client_id":101,"method":"surrounding","before":"今日は","after":"です"}"#,
        );
        assert!(r1.contains(r#""ok":true"#));
        assert!(r1.contains(r#""action":"surrounding""#));
        assert_eq!(
            bridge.backend.last_surrounding,
            Some((101, "今日は".to_string(), "です".to_string()))
        );

        let r2 = bridge
            .process_line(r#"{"id":"b","client_id":202,"method":"incognito","enabled":true}"#);
        assert!(r2.contains(r#""action":"incognito""#));
        assert_eq!(bridge.backend.last_incognito, Some((202, true)));

        let r3 = bridge.process_line(
            r#"{"id":"c","method":"delete_history","reading":"\u304b\u3093\u3058","surface":"漢字"}"#,
        );
        assert!(r3.contains(r#""action":"delete_history""#));
        assert_eq!(
            bridge.backend.last_deleted,
            Some(("かんじ".to_string(), "漢字".to_string()))
        );

        let r4 = bridge
            .process_line(r#"{"id":"d","client_id":303,"method":"reconvert","surface":"東京"}"#);
        assert!(r4.contains(r#""action":"reconvert""#));
        assert!(r4.contains(r#""candidates":["東京","別候補"]"#));
        assert!(r4.contains(r#""candidate_annotations":["名詞","注釈"]"#));

        // Client 101 and Client 303 views are isolated
        let s101 = bridge.process_line(r#"{"id":"e","client_id":101,"method":"state"}"#);
        let s303 = bridge.process_line(r#"{"id":"f","client_id":303,"method":"state"}"#);
        assert!(s101.contains(r#""preedit":"""#));
        assert!(s303.contains(r#""preedit":"東京""#));
        assert!(s303.contains(r#""selecting":true"#));

        // Reject invalid id type
        let bad_id = bridge.process_line(r#"{"id":{"nested":1},"method":"ping"}"#);
        assert!(bad_id.contains(r#""ok":false"#));
    }

    #[test]
    fn config_generators_include_real_binary_flags_and_escape_xml() {
        let fcitx = crate::generate_fcitx5_addon_conf("/usr/bin/halfcut-linux-ime", "/run/halfcutd.sock");
        assert!(fcitx.contains("BridgeBinary=/usr/bin/halfcut-linux-ime"));
        assert!(fcitx.contains("--fcitx5-stdio"));
        let ibus = crate::generate_ibus_component_xml("/opt/a&b/halfcut-linux-ime", "/tmp/h.sock");
        assert!(ibus.contains("/opt/a&amp;b/halfcut-linux-ime --ibus --endpoint /tmp/h.sock"));
        assert!(ibus.contains("https://github.com/mikan-919/halfcut"));
        assert!(!ibus.contains("example.invalid"));
        assert!(!ibus.contains("--daemon"));
    }
}
