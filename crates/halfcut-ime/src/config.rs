#![forbid(unsafe_code)]

//! Zero-dependency persistent configuration (`config.toml`) and custom romaji table loader.
//!
//! `ImeConfig` mirrors `halfcut-ipc`'s `WireImeConfig` 1-to-1 so daemon IPC and on-disk
//! TOML persistence stay strictly aligned.

use std::fs;
use std::path::{Path, PathBuf};

pub use crate::romaji_fallback::PunctuationStyle;
use crate::romaji_fallback::CustomRomajiTable;

/// Keyboard input method mode (mirrors `halfcut_ipc::WireInputMethod`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum InputMethod {
    #[default]
    Romaji,
    JisKana,
}

impl InputMethod {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Romaji => "romaji",
            Self::JisKana => "jis_kana",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "romaji" | "roman" => Some(Self::Romaji),
            "jis_kana" | "jiskana" | "kana" => Some(Self::JisKana),
            _ => None,
        }
    }
}

/// Keybinding preset profile (mirrors `halfcut_ipc::WireKeymapPreset`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum KeymapPreset {
    #[default]
    Halfcut,
    MsIme,
    Google,
    Atok,
}

impl KeymapPreset {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Halfcut => "halfcut",
            Self::MsIme => "ms_ime",
            Self::Google => "google",
            Self::Atok => "atok",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "halfcut" => Some(Self::Halfcut),
            "ms_ime" | "msime" | "ms-ime" => Some(Self::MsIme),
            "google" | "mozc" => Some(Self::Google),
            "atok" => Some(Self::Atok),
            _ => None,
        }
    }
}

/// Space character width behavior (mirrors `halfcut_ipc::WireSpaceWidth`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SpaceWidth {
    #[default]
    Context,
    Half,
    Full,
}

impl SpaceWidth {
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Context => "context",
            Self::Half => "half",
            Self::Full => "full",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "context" | "auto" => Some(Self::Context),
            "half" | "halfwidth" | "ascii" => Some(Self::Half),
            "full" | "fullwidth" | "zenkaku" => Some(Self::Full),
            _ => None,
        }
    }
}

/// Persistent IME configuration matching `halfcut_ipc::WireImeConfig` 1-to-1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImeConfig {
    pub live_conversion: bool,
    pub auto_jpen: bool,
    pub prediction_enabled: bool,
    pub special_convert_enabled: bool,
    pub incognito_mode: bool,
    pub initial_ime_enabled: bool,
    pub ctrl_double_tap_teach: bool,
    pub input_method: InputMethod,
    pub keymap_preset: KeymapPreset,
    pub punctuation_style: PunctuationStyle,
    pub space_width: SpaceWidth,
    pub show_annotations: bool,
    pub candidates_per_page: u8,
    pub excluded_apps: Vec<String>,
}

impl Default for ImeConfig {
    fn default() -> Self {
        Self {
            live_conversion: true,
            auto_jpen: true,
            prediction_enabled: true,
            special_convert_enabled: true,
            incognito_mode: false,
            initial_ime_enabled: true,
            ctrl_double_tap_teach: true,
            input_method: InputMethod::default(),
            keymap_preset: KeymapPreset::default(),
            punctuation_style: PunctuationStyle::default(),
            space_width: SpaceWidth::default(),
            show_annotations: true,
            candidates_per_page: 9,
            excluded_apps: Vec::new(),
        }
    }
}

impl ImeConfig {
    /// Serializes this configuration into a clean, human-editable `config.toml`.
    pub fn encode_toml(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("# Halfcut IME configuration\n");
        out.push_str("[ime]\n");
        out.push_str(&format!("live_conversion = {}\n", self.live_conversion));
        out.push_str(&format!("auto_jpen = {}\n", self.auto_jpen));
        out.push_str(&format!(
            "prediction_enabled = {}\n",
            self.prediction_enabled
        ));
        out.push_str(&format!(
            "special_convert_enabled = {}\n",
            self.special_convert_enabled
        ));
        out.push_str(&format!("incognito_mode = {}\n", self.incognito_mode));
        out.push_str(&format!(
            "initial_ime_enabled = {}\n",
            self.initial_ime_enabled
        ));
        out.push_str(&format!(
            "ctrl_double_tap_teach = {}\n",
            self.ctrl_double_tap_teach
        ));
        out.push_str(&format!(
            "input_method = \"{}\"\n",
            self.input_method.as_str()
        ));
        out.push_str(&format!(
            "keymap_preset = \"{}\"\n",
            self.keymap_preset.as_str()
        ));
        out.push_str(&format!(
            "punctuation_style = \"{}\"\n",
            self.punctuation_style.as_str()
        ));
        out.push_str(&format!("space_width = \"{}\"\n", self.space_width.as_str()));
        out.push_str(&format!("show_annotations = {}\n", self.show_annotations));
        out.push_str(&format!(
            "candidates_per_page = {}\n",
            self.candidates_per_page.clamp(1, 20)
        ));
        out.push_str("excluded_apps = [");
        for (i, app) in self.excluded_apps.iter().enumerate() {
            if i > 0 {
                out.push_str(", ");
            }
            out.push('"');
            out.push_str(&escape_toml_str(app));
            out.push('"');
        }
        out.push_str("]\n");
        out
    }

    /// Parses a `config.toml` document with zero external dependencies.
    /// Unknown keys and invalid values are ignored so older/newer configs stay compatible.
    pub fn decode_toml(content: &str) -> Self {
        let mut cfg = Self::default();
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let mut in_supported_section = true;

        for raw_line in content.lines() {
            let line = strip_toml_comment(raw_line).trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with('[') && line.ends_with(']') {
                let section = line[1..line.len() - 1].trim().to_ascii_lowercase();
                in_supported_section = matches!(section.as_str(), "ime" | "general" | "");
                continue;
            }
            if !in_supported_section {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim().to_ascii_lowercase();
            let val = raw_val.trim();
            match key.as_str() {
                "live_conversion" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.live_conversion = b;
                    }
                }
                "auto_jpen" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.auto_jpen = b;
                    }
                }
                "prediction_enabled" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.prediction_enabled = b;
                    }
                }
                "special_convert_enabled" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.special_convert_enabled = b;
                    }
                }
                "incognito_mode" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.incognito_mode = b;
                    }
                }
                "initial_ime_enabled" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.initial_ime_enabled = b;
                    }
                }
                "ctrl_double_tap_teach" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.ctrl_double_tap_teach = b;
                    }
                }
                "input_method" => {
                    if let Some(m) = InputMethod::from_str_name(&parse_toml_string(val)) {
                        cfg.input_method = m;
                    }
                }
                "keymap_preset" => {
                    if let Some(k) = KeymapPreset::from_str_name(&parse_toml_string(val)) {
                        cfg.keymap_preset = k;
                    }
                }
                "punctuation_style" => {
                    if let Some(p) = PunctuationStyle::from_str_name(&parse_toml_string(val)) {
                        cfg.punctuation_style = p;
                    }
                }
                "space_width" => {
                    if let Some(w) = SpaceWidth::from_str_name(&parse_toml_string(val)) {
                        cfg.space_width = w;
                    }
                }
                "show_annotations" => {
                    if let Some(b) = parse_bool(val) {
                        cfg.show_annotations = b;
                    }
                }
                "candidates_per_page" => {
                    if let Ok(n) = val.parse::<u8>() {
                        cfg.candidates_per_page = n.clamp(1, 20);
                    }
                }
                "excluded_apps" => {
                    if let Some(list) = parse_toml_string_array(val) {
                        cfg.excluded_apps = list;
                    }
                }
                _ => {}
            }
        }
        cfg
    }

    /// Loads `ImeConfig` from `path`.
    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
        Ok(Self::decode_toml(&content))
    }

    /// Atomically saves `ImeConfig` to `path` (creates parent dirs, writes `.toml.tmp`, then renames).
    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let encoded = self.encode_toml();
        let tmp_path = path.with_extension("toml.tmp");
        if fs::write(&tmp_path, encoded.as_bytes()).is_ok() {
            if fs::rename(&tmp_path, path).is_ok() {
                return Ok(());
            }
            let _ = fs::remove_file(&tmp_path);
        }
        fs::write(path, encoded.as_bytes()).map_err(|e| e.to_string())
    }
}

/// Returns the default per-user Halfcut configuration directory across Windows and Unix.
pub fn default_config_dir() -> Option<PathBuf> {
    if let Some(app_data) = std::env::var_os("APPDATA")
        && !app_data.is_empty()
    {
        return Some(PathBuf::from(app_data).join("halfcut"));
    }
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
        && !xdg.is_empty()
    {
        return Some(PathBuf::from(xdg).join("halfcut"));
    }
    if let Some(home) = std::env::var_os("HOME")
        && !home.is_empty()
    {
        return Some(PathBuf::from(home).join(".config").join("halfcut"));
    }
    None
}

/// Returns the default `config.toml` path.
pub fn default_config_path() -> Option<PathBuf> {
    default_config_dir().map(|d| d.join("config.toml"))
}

/// Returns the default `romaji_table.tsv` path.
pub fn default_romaji_table_path() -> Option<PathBuf> {
    default_config_dir().map(|d| d.join("romaji_table.tsv"))
}

/// Loads a `romaji_table.tsv` file into a [`CustomRomajiTable`].
pub fn load_romaji_table_file(path: &Path) -> Result<CustomRomajiTable, String> {
    CustomRomajiTable::load_from_file(path)
}

/// Loads the default `romaji_table.tsv` if it exists; returns an empty table if absent.
pub fn load_default_romaji_table() -> CustomRomajiTable {
    let Some(path) = default_romaji_table_path() else {
        return CustomRomajiTable::new();
    };
    if !path.is_file() {
        return CustomRomajiTable::new();
    }
    load_romaji_table_file(&path).unwrap_or_default()
}

fn parse_bool(s: &str) -> Option<bool> {
    match s.trim().to_ascii_lowercase().as_str() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                '#' => return &line[..idx],
                _ => {}
            }
        }
    }
    line
}

fn escape_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out
}

fn parse_toml_string(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('\\') => out.push('\\'),
                    Some('"') => out.push('"'),
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if let Some(inner) = trimmed
        .strip_prefix('\'')
        .and_then(|s| s.strip_suffix('\''))
    {
        return inner.to_string();
    }
    trimmed.to_string()
}

fn parse_toml_string_array(raw: &str) -> Option<Vec<String>> {
    let trimmed = raw.trim();
    let inner = trimmed.strip_prefix('[')?.strip_suffix(']')?.trim();
    if inner.is_empty() {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in inner.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else {
            match ch {
                '"' => in_double = true,
                '\'' => in_single = true,
                ',' => {
                    let elem = inner[start..idx].trim();
                    if !elem.is_empty() {
                        let parsed = parse_toml_string(elem);
                        if !parsed.is_empty() {
                            out.push(parsed);
                        }
                    }
                    start = idx + 1;
                }
                _ => {}
            }
        }
    }
    if in_double || in_single {
        return None;
    }
    let tail = inner[start..].trim();
    if !tail.is_empty() {
        let parsed = parse_toml_string(tail);
        if !parsed.is_empty() {
            out.push(parsed);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_roundtrip_and_resilience() {
        let cfg = ImeConfig {
            live_conversion: false,
            auto_jpen: true,
            prediction_enabled: false,
            special_convert_enabled: true,
            incognito_mode: true,
            initial_ime_enabled: false,
            ctrl_double_tap_teach: false,
            input_method: InputMethod::JisKana,
            keymap_preset: KeymapPreset::Atok,
            punctuation_style: PunctuationStyle::CommaPeriod,
            space_width: SpaceWidth::Full,
            show_annotations: false,
            candidates_per_page: 7,
            excluded_apps: vec![
                "KeePassXC.exe".to_string(),
                "1Password, Inc.".to_string(),
                "C:\\Apps\\Secret.exe".to_string(),
            ],
        };

        let encoded = cfg.encode_toml();
        let decoded = ImeConfig::decode_toml(&encoded);
        assert_eq!(cfg, decoded);

        // BOM, inline comments, unknown keys, single-quoted strings, and clamping
        let messy = "\u{FEFF}[ime]\n\
            unknown_key = \"ignored\"\n\
            input_method = 'jis_kana' # comment\n\
            punctuation_style = \"touten_period\"\n\
            space_width = 'auto'\n\
            candidates_per_page = 99\n\
            excluded_apps = ['AppOne', \"AppTwo\",]\n\
            [other_section]\n\
            live_conversion = false\n";
        let parsed = ImeConfig::decode_toml(messy);
        assert_eq!(parsed.input_method, InputMethod::JisKana);
        assert_eq!(parsed.punctuation_style, PunctuationStyle::ToutenPeriod);
        assert_eq!(parsed.space_width, SpaceWidth::Context);
        assert_eq!(parsed.candidates_per_page, 20);
        assert_eq!(parsed.excluded_apps, vec!["AppOne", "AppTwo"]);
        assert!(parsed.live_conversion);
    }

    #[test]
    fn save_load_and_romaji_table_file_roundtrip() {
        let dir = std::env::temp_dir().join(format!("halfcut_cfg_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg_path = dir.join("config.toml");
        let tsv_path = dir.join("romaji_table.tsv");

        fs::create_dir_all(&dir).unwrap();
        fs::write(&tsv_path, "# custom\n;\tん\n").unwrap();

        let cfg = ImeConfig {
            keymap_preset: KeymapPreset::Google,
            excluded_apps: vec!["KeePassXC.exe".to_string()],
            ..ImeConfig::default()
        };
        cfg.save_to_file(&cfg_path).unwrap();
        let loaded = ImeConfig::load_from_file(&cfg_path).unwrap();
        assert_eq!(loaded, cfg);

        let table = load_romaji_table_file(&tsv_path).unwrap();
        assert_eq!(table.len(), 1);
        assert_eq!(table.rules()[0], (";".to_string(), "ん".to_string()));

        let _ = fs::remove_dir_all(&dir);
    }
}
