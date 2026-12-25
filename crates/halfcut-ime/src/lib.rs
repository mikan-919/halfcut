#![forbid(unsafe_code)]

//! Halfcut IME session state machine:
//! - Mode-less automatic Japanese/English recognition (`自動日英認識`: `今日はgoogleで検索`, `I want to go`)
//! - Flicker-free Live Kanji Conversion (`ライブ変換`: `>= 2` morae, consonant-tail hold, prefix hysteresis,
//!   and `O(1)` per-chunk `Galois-03a` neural score caching)
//! - Exact-reading & consonant-subsequence Mozc OSS + SCOWL (`HCDICT02`) Viterbi + Backward A* lattice
//!   (`anmrsgkhni` -> `あんまりすごくはない`, `nhng` -> `日本語`, `rgt` -> `ありがとう`)
//! - Multi-bunsetsu segmentation, boundary resize (`Shift+←`/`Shift+→`), focus move (`←`/`→`),
//!   partial commit (`Ctrl+Down`), 128-entry single-kanji/homophone expansion with paging (`PageUp`/`PageDown`),
//!   homophone/script annotations, predictive completion, dynamic special conversions (date/calc/Unicode/postal/emoji),
//!   reconversion, undo commit, incognito mode, JIS Kana with dakuten composition, surrounding text,
//!   and per-client state snapshot isolation
//! - Meltype-style forced Kana / forced Japanese / forced English conversion (`F6`..`F10`, `Ctrl+J`/`K`/`L`/`;`,
//!   `無変換`, `変換`, mid-composition `半角/全角` JP ⇔ EN flip), `Shift+Space`, step-back `Escape`, & ZBT learning

pub mod annotations;
pub mod config;
pub mod history;
pub mod jpen_segmenter;
pub mod lattice;
pub mod romaji_fallback;
pub mod special_convert;
pub mod user_lexicon;

pub use config::{ImeConfig, InputMethod, KeymapPreset, SpaceWidth};
pub use history::{HistoryEntry, MAX_HISTORY_ENTRIES, UserHistory};
pub use romaji_fallback::{CustomRomajiTable, PunctuationStyle};
pub use special_convert::SpecialCandidate;
pub use user_lexicon::{
    ExpandedUserSpan, MAX_USER_LEXICON_ENTRIES, UserLexEntry, UserLexicon, UserPos,
    UserReadingSpan,
};

use std::sync::Arc;

use halfcut_engine::{ConvertOptions, HalfcutEngine};

use crate::jpen_segmenter::{JpEnSpan, LearnedLangPref, SegmentedInput, segment_mixed_input};
use crate::lattice::{LatticePath, MozcLatticeDict};

pub const MAX_PREEDIT_BYTES: usize = 1024;
const MAX_EXACT_READING_CANDIDATES: usize = 128;
const MAX_PREDICTION_CANDIDATES: usize = 9;
const MAX_SURROUNDING_SNAPSHOT_BYTES: usize = 256;
const SHORTHAND_CONFIDENCE_FLOOR_PER_BYTE: f32 = -1.55;
const FALLBACK_CONFIDENCE_FLOOR_PER_BYTE: f32 = -2.80;
const MOZC_COST_PER_NAT: f32 = 650.0;
const NEURAL_RERANK_WEIGHT: f32 = 0.72;
const KANJI_BYTE_ENTROPY_COMPENSATION_NATS: f32 = 1.05;
const PREFIX_HYSTERESIS_BONUS_NATS: f32 = 0.35;
const MAX_NEURAL_RERANK_PATHS: usize = 8;
const MAX_CHUNK_READING_CHARS: usize = 10;
const CHUNK_AMBIGUITY_COST_WINDOW: i64 = 1_800;
const MAX_CHUNK_SCORE_CACHE_ENTRIES: usize = 128;

const BUILTIN_PREDICTIONS: &[(&str, &str)] = &[
    ("おつかれさまです", "お疲れ様です。"),
    ("おせわになっております", "お世話になっております。"),
    ("よろしくおねがいいたします", "よろしくお願いいたします。"),
    ("ありがとうございます", "ありがとうございます。"),
    ("かくにんいたしました", "確認いたしました。"),
    ("しょうちいたしました", "承知いたしました。"),
    ("りょうかいいたしました", "了解いたしました。"),
    ("もうしわけございません", "申し訳ございません。"),
    ("おねがいいたします", "お願いいたします。"),
    ("ごれんらくありがとうございます", "ご連絡ありがとうございます。"),
    ("ごかくにんよろしくおねがいいたします", "ご確認よろしくお願いいたします。"),
    ("しつれいいたします", "失礼いたします。"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyInput {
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
    /// 1-stroke direct commit as pure Hiragana (`Shift+F6` / `Ctrl+Shift+J`).
    CommitHiragana,
    /// 1-stroke direct commit as Full-width Katakana (`Shift+F7` / `Ctrl+Shift+K`).
    CommitKatakana,
    /// 1-stroke direct commit as Half-width Katakana (`Shift+F8` / `Ctrl+Shift+O`).
    CommitHalfKatakana,
    /// 1-stroke direct commit as Full-width Alphanumeric (`Shift+F9` / `Ctrl+Shift+L`).
    CommitFullAscii,
    /// 1-stroke direct commit as Half-width ASCII (`F11` / `Shift+F10`, teaching ZBT English immediately!).
    CommitAscii,
    /// Mid-composition language flip (`半角/全角` / `Alt+~` while composing: Japanese ⇔ Raw ASCII).
    TogglePreeditLang,
    /// Forced Japanese Kana-Kanji conversion (`変換` / `VK_CONVERT`, bypassing English auto-detect).
    ForceJapanese,
    CandidateIndex(usize),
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

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum AsciiCaseCycle {
    #[default]
    AsTyped,
    Lower,
    Upper,
    Title,
}

impl AsciiCaseCycle {
    const fn next(self, raw_is_all_lower: bool) -> Self {
        match self {
            Self::AsTyped => {
                if raw_is_all_lower {
                    Self::Upper
                } else {
                    Self::Lower
                }
            }
            Self::Lower => Self::Upper,
            Self::Upper => Self::Title,
            Self::Title => Self::AsTyped,
        }
    }

    fn apply(self, raw: &str) -> String {
        match self {
            Self::AsTyped => raw.to_string(),
            Self::Lower => raw.to_ascii_lowercase(),
            Self::Upper => raw.to_ascii_uppercase(),
            Self::Title => to_ascii_title_case(raw),
        }
    }
}

fn to_ascii_title_case(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut at_word_head = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphabetic() {
            if at_word_head {
                out.push(ch.to_ascii_uppercase());
                at_word_head = false;
            } else {
                out.push(ch.to_ascii_lowercase());
            }
        } else {
            out.push(ch);
            at_word_head = matches!(ch, ' ' | '_' | '-' | '/' | '.');
        }
    }
    out
}

/// Persistent session-wide forced Kana / Katakana input mode (selectable from the System Tray or IPC).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum ForcedInputMode {
    #[default]
    Auto,
    Hiragana,
    Katakana,
    HalfKatakana,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum PreeditOverride {
    #[default]
    Auto,
    /// `F6` / `Ctrl+J` / `Ctrl+U`: sticky full Hiragana (`強制かな変換`), ignoring English auto-detect & live Kanji.
    ForceHiragana,
    /// `F7` / `Ctrl+K` / `Ctrl+I`: sticky Full-width Katakana (`強制全角カタカナ`).
    ForceKatakana,
    /// `F8` / `Ctrl+O`: sticky Half-width Katakana (`強制半角ｶﾀｶﾅ`).
    ForceHalfKatakana,
    /// `F9` / `Ctrl+L` / `Ctrl+P`: sticky Full-width Alphanumeric (`強制全角英数`, repeated presses cycle case!).
    ForceFullAscii(AsciiCaseCycle),
    /// `F10` / `無変換` / `Ctrl+;` / `Ctrl+T` / mid-composition `半角/全角` -> EN (`強制英字変換`, repeated presses cycle case!).
    ForceAscii(AsciiCaseCycle),
    /// `変換` (`VK_CONVERT`) / mid-composition `半角/全角` -> JP (`強制日本語変換`, bypassing English auto-detect).
    ForceJapanese,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum ImePhase {
    #[default]
    Idle,
    Composing,
    Selecting,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct SegmentView {
    pub display: String,
    pub reading: String,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ImeView {
    pub phase: ImePhase,
    pub is_prediction: bool,
    pub raw_preedit: String,
    pub display_preedit: String,
    pub caret_pos: usize,
    pub segments: Vec<SegmentView>,
    pub focused_segment: usize,
    pub candidates: Vec<String>,
    pub candidate_annotations: Vec<String>,
    pub selected_idx: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ImeOutcome {
    PassThrough,
    Updated(ImeView),
    Committed { text: String, view: ImeView },
    Cancelled(ImeView),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BunsetsuClause {
    reading: String,
    raw_slice: String,
    candidates: Vec<String>,
    annotations: Vec<String>,
    selected_idx: usize,
}

impl BunsetsuClause {
    fn selected_surface(&self) -> &str {
        self.candidates
            .get(self.selected_idx)
            .map(String::as_str)
            .unwrap_or_else(|| self.reading.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct LastCommitRecord {
    raw_preedit: String,
    committed_text: String,
    bunsetsu: Vec<BunsetsuClause>,
    focused_bunsetsu: usize,
}

/// Per-client uncommitted session state snapshot so `halfcutd` can share one
/// `HalfcutEngine` + dictionary across applications while isolating every client's preedit.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientSessionSnapshot {
    phase: ImePhase,
    raw_preedit: String,
    cursor_char_idx: usize,
    display_preedit: String,
    bunsetsu: Vec<BunsetsuClause>,
    focused_bunsetsu: usize,
    candidates: Vec<String>,
    candidate_annotations: Vec<String>,
    selected_idx: usize,
    is_prediction: bool,
    hiragana_locked: bool,
    resolve_trailing_n_in_preview: bool,
    preedit_override: PreeditOverride,
    ends_with_english: bool,
    is_all_english: bool,
    last_stable_prefix: String,
    last_stable_surface: String,
    last_live_segments: Vec<(String, String)>,
    last_commit: Option<LastCommitRecord>,
    client_incognito: bool,
    surrounding_before: String,
    surrounding_after: String,
}

pub struct ImeSession {
    engine: HalfcutEngine,
    dict: Option<Arc<MozcLatticeDict>>,
    opts: ConvertOptions,
    config: ImeConfig,
    custom_romaji: CustomRomajiTable,
    tz_offset_secs: i32,
    forced_input_mode: ForcedInputMode,
    phase: ImePhase,
    raw_preedit: String,
    cursor_char_idx: usize,
    display_preedit: String,
    bunsetsu: Vec<BunsetsuClause>,
    focused_bunsetsu: usize,
    candidates: Vec<String>,
    candidate_annotations: Vec<String>,
    selected_idx: usize,
    is_prediction: bool,
    hiragana_locked: bool,
    resolve_trailing_n_in_preview: bool,
    preedit_override: PreeditOverride,
    ends_with_english: bool,
    is_all_english: bool,
    last_stable_prefix: String,
    last_stable_surface: String,
    last_live_segments: Vec<(String, String)>,
    chunk_score_cache: Vec<(String, Vec<(String, f32)>)>,
    last_commit: Option<LastCommitRecord>,
    client_incognito: bool,
    surrounding_before: String,
    surrounding_after: String,
    user_lexicon: UserLexicon,
    user_history: UserHistory,
}

impl ImeSession {
    pub fn new(engine: HalfcutEngine) -> Self {
        Self::with_options_and_dict(engine, ConvertOptions::default(), None)
    }

    pub fn with_dictionary(engine: HalfcutEngine, dict: Option<Arc<MozcLatticeDict>>) -> Self {
        Self::with_options_and_dict(engine, ConvertOptions::default(), dict)
    }

    pub fn with_options(engine: HalfcutEngine, opts: ConvertOptions) -> Self {
        Self::with_options_and_dict(engine, opts, None)
    }

    pub fn with_options_and_dict(
        engine: HalfcutEngine,
        opts: ConvertOptions,
        dict: Option<Arc<MozcLatticeDict>>,
    ) -> Self {
        Self {
            engine,
            dict,
            opts,
            config: ImeConfig::default(),
            custom_romaji: CustomRomajiTable::new(),
            tz_offset_secs: special_convert::detect_local_tz_offset_secs(),
            forced_input_mode: ForcedInputMode::Auto,
            phase: ImePhase::Idle,
            raw_preedit: String::new(),
            cursor_char_idx: 0,
            display_preedit: String::new(),
            bunsetsu: Vec::new(),
            focused_bunsetsu: 0,
            candidates: Vec::new(),
            candidate_annotations: Vec::new(),
            selected_idx: 0,
            is_prediction: false,
            hiragana_locked: false,
            resolve_trailing_n_in_preview: false,
            preedit_override: PreeditOverride::Auto,
            ends_with_english: false,
            is_all_english: false,
            last_stable_prefix: String::new(),
            last_stable_surface: String::new(),
            last_live_segments: Vec::new(),
            chunk_score_cache: Vec::new(),
            last_commit: None,
            client_incognito: false,
            surrounding_before: String::new(),
            surrounding_after: String::new(),
            user_lexicon: UserLexicon::new(),
            user_history: UserHistory::new(),
        }
    }

    pub fn config(&self) -> &ImeConfig {
        &self.config
    }

    pub fn set_config(&mut self, config: ImeConfig) {
        self.config = config;
        self.invalidate_caches();
        if self.phase == ImePhase::Composing {
            self.update_composing_preview();
        } else if self.phase == ImePhase::Selecting {
            self.refresh_selecting_annotations();
        }
    }

    pub fn custom_romaji(&self) -> &CustomRomajiTable {
        &self.custom_romaji
    }

    pub fn set_custom_romaji(&mut self, table: CustomRomajiTable) {
        self.custom_romaji = table;
        self.invalidate_caches();
        if self.phase == ImePhase::Composing {
            self.update_composing_preview();
        }
    }

    pub const fn tz_offset_secs(&self) -> i32 {
        self.tz_offset_secs
    }

    pub fn set_tz_offset_secs(&mut self, offset_secs: i32) {
        self.tz_offset_secs = offset_secs;
    }

    pub fn user_lexicon(&self) -> &UserLexicon {
        &self.user_lexicon
    }

    pub fn user_lexicon_mut(&mut self) -> &mut UserLexicon {
        self.invalidate_caches();
        &mut self.user_lexicon
    }

    pub fn set_user_lexicon(&mut self, lexicon: UserLexicon) {
        self.user_lexicon = lexicon;
        self.invalidate_caches();
    }

    pub fn user_history(&self) -> &UserHistory {
        &self.user_history
    }

    pub fn user_history_mut(&mut self) -> &mut UserHistory {
        self.invalidate_caches();
        &mut self.user_history
    }

    pub fn set_user_history(&mut self, history: UserHistory) {
        self.user_history = history;
        self.invalidate_caches();
    }

    pub fn dictionary(&self) -> Option<&Arc<MozcLatticeDict>> {
        self.dict.as_ref()
    }

    pub fn set_dictionary(&mut self, dict: Option<Arc<MozcLatticeDict>>) {
        self.dict = dict;
        self.invalidate_caches();
    }

    pub const fn is_live_conversion(&self) -> bool {
        self.config.live_conversion
    }

    pub fn set_live_conversion(&mut self, enabled: bool) {
        self.config.live_conversion = enabled;
        self.last_stable_prefix.clear();
        self.last_stable_surface.clear();
        if self.phase == ImePhase::Composing {
            self.update_composing_preview();
        }
    }

    pub const fn is_auto_jpen(&self) -> bool {
        self.config.auto_jpen
    }

    pub fn set_auto_jpen(&mut self, enabled: bool) {
        self.config.auto_jpen = enabled;
        self.last_stable_prefix.clear();
        self.last_stable_surface.clear();
        if self.phase == ImePhase::Composing {
            self.update_composing_preview();
        }
    }

    pub const fn forced_input_mode(&self) -> ForcedInputMode {
        self.forced_input_mode
    }

    pub fn set_forced_input_mode(&mut self, mode: ForcedInputMode) {
        self.forced_input_mode = mode;
        self.invalidate_caches();
        if self.phase == ImePhase::Composing {
            self.apply_default_forced_input_override();
            self.update_composing_preview();
        }
    }

    pub const fn is_incognito(&self) -> bool {
        self.config.incognito_mode || self.client_incognito
    }

    pub fn set_client_incognito(&mut self, incognito: bool) {
        self.client_incognito = incognito;
    }

    pub fn set_surrounding_text(&mut self, before: &str, after: &str) {
        self.surrounding_before = utf8_tail_slice(before, MAX_SURROUNDING_SNAPSHOT_BYTES).to_string();
        self.surrounding_after = utf8_head_slice(after, MAX_SURROUNDING_SNAPSHOT_BYTES).to_string();
        self.engine.prime_surrounding_context(before);
    }

    pub fn last_committed_text(&self) -> Option<&str> {
        self.last_commit.as_ref().map(|r| r.committed_text.as_str())
    }

    /// Saves the active client's uncommitted state into a snapshot and resets per-client slots to `Idle`,
    /// preserving the shared neural engine, dictionary, config, lexicon, and history.
    pub fn take_client_snapshot(&mut self) -> ClientSessionSnapshot {
        self.invalidate_caches();
        ClientSessionSnapshot {
            phase: std::mem::take(&mut self.phase),
            raw_preedit: std::mem::take(&mut self.raw_preedit),
            cursor_char_idx: std::mem::take(&mut self.cursor_char_idx),
            display_preedit: std::mem::take(&mut self.display_preedit),
            bunsetsu: std::mem::take(&mut self.bunsetsu),
            focused_bunsetsu: std::mem::take(&mut self.focused_bunsetsu),
            candidates: std::mem::take(&mut self.candidates),
            candidate_annotations: std::mem::take(&mut self.candidate_annotations),
            selected_idx: std::mem::take(&mut self.selected_idx),
            is_prediction: std::mem::take(&mut self.is_prediction),
            hiragana_locked: std::mem::take(&mut self.hiragana_locked),
            resolve_trailing_n_in_preview: std::mem::take(&mut self.resolve_trailing_n_in_preview),
            preedit_override: std::mem::take(&mut self.preedit_override),
            ends_with_english: std::mem::take(&mut self.ends_with_english),
            is_all_english: std::mem::take(&mut self.is_all_english),
            last_stable_prefix: std::mem::take(&mut self.last_stable_prefix),
            last_stable_surface: std::mem::take(&mut self.last_stable_surface),
            last_live_segments: std::mem::take(&mut self.last_live_segments),
            last_commit: self.last_commit.take(),
            client_incognito: std::mem::take(&mut self.client_incognito),
            surrounding_before: std::mem::take(&mut self.surrounding_before),
            surrounding_after: std::mem::take(&mut self.surrounding_after),
        }
    }

    /// Restores a previously taken per-client snapshot and re-primes surrounding context.
    pub fn restore_client_snapshot(&mut self, snap: ClientSessionSnapshot) {
        self.invalidate_caches();
        self.phase = snap.phase;
        self.raw_preedit = snap.raw_preedit;
        let max_chars = self.raw_preedit.chars().count();
        self.cursor_char_idx = snap.cursor_char_idx.min(max_chars);
        self.display_preedit = snap.display_preedit;
        self.bunsetsu = snap.bunsetsu;
        self.focused_bunsetsu = if self.bunsetsu.is_empty() {
            0
        } else {
            snap.focused_bunsetsu.min(self.bunsetsu.len() - 1)
        };
        self.candidates = snap.candidates;
        self.candidate_annotations = snap.candidate_annotations;
        if self.candidate_annotations.len() != self.candidates.len() {
            self.candidate_annotations
                .resize(self.candidates.len(), String::new());
        }
        self.selected_idx = if self.candidates.is_empty() {
            0
        } else {
            snap.selected_idx.min(self.candidates.len() - 1)
        };
        self.is_prediction = snap.is_prediction;
        self.hiragana_locked = snap.hiragana_locked;
        self.resolve_trailing_n_in_preview = snap.resolve_trailing_n_in_preview;
        self.preedit_override = snap.preedit_override;
        self.ends_with_english = snap.ends_with_english;
        self.is_all_english = snap.is_all_english;
        self.last_stable_prefix = snap.last_stable_prefix;
        self.last_stable_surface = snap.last_stable_surface;
        self.last_live_segments = snap.last_live_segments;
        self.last_commit = snap.last_commit;
        self.client_incognito = snap.client_incognito;
        self.surrounding_before = snap.surrounding_before;
        self.surrounding_after = snap.surrounding_after;
        self.engine
            .prime_surrounding_context(&self.surrounding_before);
    }

    /// Clears learned ZBT adapters/episodic memory and selection history while keeping user dictionary entries.
    pub fn reset_learning(&mut self) {
        self.user_history.clear();
        self.engine.reset_learning();
        self.invalidate_caches();
    }

    /// Removes a `(reading, surface)` candidate from `UserHistory` and forgets/suppresses it in ZBT.
    pub fn delete_candidate_history(&mut self, reading: &str, surface: &str) -> bool {
        if (reading.is_empty() && surface.is_empty()) || surface.is_empty() {
            return false;
        }
        let mut removed = self.user_history.delete(reading, surface);
        if !reading.is_empty() {
            removed |= self.engine.forget_learned(reading.as_bytes(), surface);
            if reading.is_ascii() {
                let hira = self.romaji_to_hira_configured(reading, true);
                if !hira.is_empty() && hira != reading {
                    removed |= self.user_history.delete(&hira, surface);
                    removed |= self.engine.forget_learned(hira.as_bytes(), surface);
                }
            }
        }
        self.invalidate_caches();
        removed
    }

    fn apply_default_forced_input_override(&mut self) {
        match self.forced_input_mode {
            ForcedInputMode::Auto => {
                self.preedit_override = PreeditOverride::Auto;
                self.hiragana_locked = false;
            }
            ForcedInputMode::Hiragana => {
                self.preedit_override = PreeditOverride::ForceHiragana;
                self.hiragana_locked = true;
            }
            ForcedInputMode::Katakana => {
                self.preedit_override = PreeditOverride::ForceKatakana;
                self.hiragana_locked = false;
            }
            ForcedInputMode::HalfKatakana => {
                self.preedit_override = PreeditOverride::ForceHalfKatakana;
                self.hiragana_locked = false;
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyInput) -> ImeOutcome {
        match self.phase {
            ImePhase::Idle => self.handle_idle(key),
            ImePhase::Composing => self.handle_composing(key),
            ImePhase::Selecting => self.handle_selecting(key),
        }
    }

    pub fn convert_once(&mut self, raw_keys: &str, top_k: usize) -> Vec<String> {
        let k = top_k.max(1);
        let mut out = self.compute_ranked_candidates(raw_keys, k, false);
        out.truncate(k);
        out
    }

    pub fn commit_explicit(&mut self, raw_keys: &str, committed_text: &str) {
        self.commit_to_engine(raw_keys, committed_text);
    }

    /// Applies an explicit user correction (`Ctrl` double-tap inline feedback box):
    /// promotes `(raw_keys / reading_hira -> committed_text)` to #1 in `UserLexicon`,
    /// runs reinforced ZBT fast-weight plasticity, and clears active preedit state.
    pub fn teach_commit(&mut self, raw_keys: &str, committed_text: &str) {
        let raw_trimmed = raw_keys.trim();
        if raw_trimmed.is_empty() || committed_text.is_empty() {
            self.clear_preedit_state();
            return;
        }
        self.invalidate_caches();
        let _ = self.user_lexicon.teach(raw_trimmed, committed_text);
        if !self.is_incognito() {
            if raw_trimmed.len() <= 64 && committed_text.len() <= 128 {
                self.engine
                    .teach_clause(raw_trimmed.as_bytes(), committed_text);
            }
            let hira = self.romaji_to_hira_configured(raw_trimmed, true);
            if !hira.is_empty()
                && hira != raw_trimmed
                && !hira.chars().any(|c| c.is_ascii_alphabetic())
                && hira.len() <= 64
                && committed_text.len() <= 128
            {
                self.engine.teach_clause(hira.as_bytes(), committed_text);
            }
            self.user_history
                .record(raw_trimmed, &self.reading_for_history(raw_trimmed), committed_text);
        }
        self.clear_preedit_state();
    }

    /// Restores a previously suspended `raw_keys` preedit string (e.g. when `Esc` cancels the
    /// `Ctrl` double-tap feedback box so the user returns to their composition intact).
    pub fn restore_preedit(&mut self, raw_keys: &str) -> ImeView {
        self.clear_preedit_state();
        let mut clean = String::new();
        for c in raw_keys.chars() {
            if !(is_printable_ascii(c) || c == ' ' || !c.is_control()) {
                continue;
            }
            if clean.len() + c.len_utf8() > MAX_PREEDIT_BYTES {
                break;
            }
            clean.push(c);
        }
        if !clean.is_empty() {
            self.phase = ImePhase::Composing;
            self.apply_default_forced_input_override();
            self.cursor_char_idx = clean.chars().count();
            self.raw_preedit = clean;
            self.update_composing_preview();
        }
        self.view()
    }

    /// Reverse-looks up the reading of `surface` (`UserLexicon` -> `UserHistory` -> `dict.reverse_lookup_reading`
    /// -> Katakana-to-Hiragana) and enters `Selecting` with alternative candidates ordered ahead of `surface`.
    pub fn reconvert(&mut self, surface: &str) -> ImeView {
        let target = surface.trim_matches(['\r', '\n', '\0']);
        if target.is_empty() {
            return self.view();
        }
        let reading = self.reverse_lookup_surface_reading(target);
        let Some(reading) = reading else {
            return self.view();
        };
        if reading.is_empty() {
            return self.view();
        }

        self.clear_preedit_state();
        self.phase = ImePhase::Selecting;
        self.raw_preedit = reading.clone();
        self.cursor_char_idx = reading.chars().count();
        self.is_prediction = false;
        self.hiragana_locked = false;
        self.preedit_override = PreeditOverride::ForceJapanese;

        let mut clause = self.build_clause_for_reading(&reading, &reading, true);
        // Move candidates different from the original `target` to the front so re-conversion immediately offers alternatives.
        let mut others: Vec<(String, String)> = Vec::with_capacity(clause.candidates.len());
        let mut same: Vec<(String, String)> = Vec::new();
        for (c, a) in clause
            .candidates
            .into_iter()
            .zip(clause.annotations)
        {
            if c == target {
                same.push((c, a));
            } else {
                others.push((c, a));
            }
        }
        others.extend(same);
        if others.is_empty() {
            let note = self.annotate_single_candidate(&reading, target, &[], None);
            others.push((target.to_string(), note));
        }
        clause.candidates = others.iter().map(|(c, _)| c.clone()).collect();
        clause.annotations = others.into_iter().map(|(_, a)| a).collect();
        clause.selected_idx = 0;

        self.bunsetsu = vec![clause];
        self.focused_bunsetsu = 0;
        self.sync_from_bunsetsu();
        self.view()
    }

    pub fn view(&self) -> ImeView {
        let segments: Vec<SegmentView> = if self.phase == ImePhase::Selecting {
            self.bunsetsu
                .iter()
                .map(|c| SegmentView {
                    display: c.selected_surface().to_string(),
                    reading: c.reading.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        let focused_segment = if self.phase == ImePhase::Selecting && !self.bunsetsu.is_empty() {
            self.focused_bunsetsu.min(self.bunsetsu.len() - 1)
        } else {
            0
        };
        let caret_pos = self.compute_caret_pos();
        let mut candidate_annotations = self.candidate_annotations.clone();
        if candidate_annotations.len() != self.candidates.len() {
            candidate_annotations.resize(self.candidates.len(), String::new());
        }
        ImeView {
            phase: self.phase.clone(),
            is_prediction: self.is_prediction,
            raw_preedit: self.raw_preedit.clone(),
            display_preedit: self.display_preedit.clone(),
            caret_pos,
            segments,
            focused_segment,
            candidates: self.candidates.clone(),
            candidate_annotations,
            selected_idx: self.selected_idx,
        }
    }

    pub fn reset_preedit(&mut self) -> ImeView {
        self.clear_preedit_state();
        self.view()
    }

    pub fn reset_all(&mut self) {
        self.clear_preedit_state();
        self.last_commit = None;
        self.surrounding_before.clear();
        self.surrounding_after.clear();
        self.invalidate_caches();
        self.engine.reset_session();
    }

    pub fn engine(&self) -> &HalfcutEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut HalfcutEngine {
        self.invalidate_caches();
        &mut self.engine
    }

    fn invalidate_caches(&mut self) {
        self.chunk_score_cache.clear();
        self.last_stable_prefix.clear();
        self.last_stable_surface.clear();
        self.last_live_segments.clear();
    }

    fn page_size(&self) -> usize {
        (self.config.candidates_per_page as usize).clamp(1, 20)
    }

    fn romaji_to_hira_configured(&self, input: &str, resolve_trailing_n: bool) -> String {
        romaji_fallback::romaji_to_hiragana_with_options(
            input,
            resolve_trailing_n,
            self.config.punctuation_style,
            self.custom_romaji.rules(),
        )
    }

    fn reading_for_history(&self, raw_keys: &str) -> String {
        if raw_keys.is_empty() {
            return String::new();
        }
        if !raw_keys.is_ascii() {
            return katakana_to_hiragana_str(raw_keys);
        }
        let hira = self.romaji_to_hira_configured(raw_keys, true);
        if !hira.is_empty() && !hira.chars().any(|c| c.is_ascii_alphabetic()) {
            hira
        } else {
            raw_keys.to_ascii_lowercase()
        }
    }

    fn reverse_lookup_surface_reading(&self, surface: &str) -> Option<String> {
        // 1. UserLexicon reverse lookup
        for e in self.user_lexicon.entries() {
            if !e.pos.is_suppression() && e.surface == surface {
                if !e.reading_hira.is_empty() {
                    return Some(e.reading_hira.clone());
                }
                if !e.raw_key.is_empty() {
                    let hira = self.romaji_to_hira_configured(&e.raw_key, true);
                    if !hira.is_empty() {
                        return Some(hira);
                    }
                }
            }
        }
        // 2. UserHistory reverse lookup (highest count / latest sequence)
        if let Some(best) = self
            .user_history
            .entries()
            .iter()
            .filter(|e| e.surface == surface && !e.reading_hira.is_empty())
            .max_by_key(|e| (e.count, e.last_seq))
        {
            return Some(best.reading_hira.clone());
        }
        // 3. Dictionary reverse lookup
        if let Some(ref dict) = self.dict
            && let Some(r) = dict.reverse_lookup_reading(surface)
        {
            return Some(r);
        }
        // 4. Katakana -> Hiragana fallback (and pure Hiragana passthrough)
        if let Some(hira) = katakana_to_hiragana_if_kana(surface) {
            return Some(hira);
        }
        None
    }

    fn insert_char_at_cursor(&mut self, c: char) {
        let byte_idx = byte_index_of_char(&self.raw_preedit, self.cursor_char_idx);
        self.raw_preedit.insert(byte_idx, c);
        self.cursor_char_idx += 1;
    }

    fn try_combine_dakuten_at_cursor(&mut self, mark: char) -> bool {
        if self.cursor_char_idx == 0 {
            return false;
        }
        let prev_char_idx = self.cursor_char_idx - 1;
        let prev_byte_idx = byte_index_of_char(&self.raw_preedit, prev_char_idx);
        let Some(prev_ch) = self.raw_preedit[prev_byte_idx..].chars().next() else {
            return false;
        };
        let Some(combined) = romaji_fallback::combine_dakuten(prev_ch, mark) else {
            return false;
        };
        let new_len = self.raw_preedit.len() - prev_ch.len_utf8() + combined.len_utf8();
        if new_len > MAX_PREEDIT_BYTES {
            return false;
        }
        self.raw_preedit.remove(prev_byte_idx);
        self.raw_preedit.insert(prev_byte_idx, combined);
        true
    }

    fn remove_char_before_cursor(&mut self) -> bool {
        if self.cursor_char_idx == 0 {
            return false;
        }
        self.cursor_char_idx -= 1;
        let byte_idx = byte_index_of_char(&self.raw_preedit, self.cursor_char_idx);
        self.raw_preedit.remove(byte_idx);
        true
    }

    fn remove_char_at_cursor(&mut self) -> bool {
        let total = self.raw_preedit.chars().count();
        if self.cursor_char_idx >= total {
            return false;
        }
        let byte_idx = byte_index_of_char(&self.raw_preedit, self.cursor_char_idx);
        self.raw_preedit.remove(byte_idx);
        true
    }

    fn compute_caret_pos(&self) -> usize {
        match self.phase {
            ImePhase::Idle => 0,
            ImePhase::Selecting => {
                if self.bunsetsu.is_empty() {
                    return self.display_preedit.chars().count();
                }
                let focus = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
                let mut pos = 0usize;
                for clause in &self.bunsetsu[..=focus] {
                    pos += clause.selected_surface().chars().count();
                }
                pos.min(self.display_preedit.chars().count())
            }
            ImePhase::Composing => {
                let raw_chars = self.raw_preedit.chars().count();
                let display_chars = self.display_preedit.chars().count();
                if self.cursor_char_idx >= raw_chars {
                    return display_chars;
                }
                if self.cursor_char_idx == 0 {
                    return 0;
                }
                let prefix_end = byte_index_of_char(&self.raw_preedit, self.cursor_char_idx);
                let prefix = &self.raw_preedit[..prefix_end];
                let converted_len = match self.preedit_override {
                    PreeditOverride::ForceAscii(cycle) => cycle.apply(prefix).chars().count(),
                    PreeditOverride::ForceFullAscii(cycle) => {
                        jpen_segmenter::to_fullwidth_ascii(&cycle.apply(prefix))
                            .chars()
                            .count()
                    }
                    PreeditOverride::ForceHiragana => {
                        let lower = prefix.to_ascii_lowercase();
                        self.preview_hiragana(&lower, self.resolve_trailing_n_in_preview)
                            .chars()
                            .count()
                    }
                    PreeditOverride::ForceKatakana => {
                        let lower = prefix.to_ascii_lowercase();
                        let h = self.preview_hiragana(&lower, self.resolve_trailing_n_in_preview);
                        jpen_segmenter::to_fullwidth_katakana(&h).chars().count()
                    }
                    PreeditOverride::ForceHalfKatakana => {
                        let lower = prefix.to_ascii_lowercase();
                        let h = self.preview_hiragana(&lower, self.resolve_trailing_n_in_preview);
                        jpen_segmenter::to_halfwidth_katakana(&h).chars().count()
                    }
                    PreeditOverride::Auto | PreeditOverride::ForceJapanese => {
                        if self.is_all_english {
                            prefix.chars().count()
                        } else {
                            self.segment_raw(prefix).mixed_yomi_live.chars().count()
                        }
                    }
                };
                converted_len.min(display_chars)
            }
        }
    }

    fn preview_hiragana(&self, lower_input: &str, resolve_trailing_n: bool) -> String {
        if resolve_trailing_n {
            self.romaji_to_hira_configured(lower_input, true)
        } else if lower_input.is_ascii() && self.custom_romaji.is_empty() {
            let (_, tail, stable_hira) = jpen_segmenter::split_japanese_pending_tail(lower_input);
            let styled = apply_punctuation_style(&stable_hira, self.config.punctuation_style);
            format!("{styled}{tail}")
        } else {
            self.romaji_to_hira_configured(lower_input, false)
        }
    }

    fn handle_idle(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                self.phase = ImePhase::Composing;
                self.resolve_trailing_n_in_preview = false;
                self.apply_default_forced_input_override();
                self.cursor_char_idx = 0;
                self.insert_char_at_cursor(c);
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::KanaChar(c) => {
                self.phase = ImePhase::Composing;
                self.resolve_trailing_n_in_preview = false;
                self.apply_default_forced_input_override();
                self.cursor_char_idx = 0;
                self.insert_char_at_cursor(c);
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::UndoCommit => self.undo_last_commit(),
            _ => ImeOutcome::PassThrough,
        }
    }

    fn undo_last_commit(&mut self) -> ImeOutcome {
        let Some(rec) = self.last_commit.take() else {
            return ImeOutcome::PassThrough;
        };
        self.invalidate_caches();
        self.raw_preedit = rec.raw_preedit;
        self.cursor_char_idx = self.raw_preedit.chars().count();
        self.is_prediction = false;
        if !rec.bunsetsu.is_empty() {
            self.phase = ImePhase::Selecting;
            self.bunsetsu = rec.bunsetsu;
            self.focused_bunsetsu = rec.focused_bunsetsu.min(self.bunsetsu.len() - 1);
            self.sync_from_bunsetsu();
        } else {
            self.phase = ImePhase::Composing;
            self.bunsetsu.clear();
            self.focused_bunsetsu = 0;
            self.update_composing_preview();
        }
        ImeOutcome::Updated(self.view())
    }

    fn handle_composing(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                self.resolve_trailing_n_in_preview = false;
                if self.raw_preedit.len() + c.len_utf8() > MAX_PREEDIT_BYTES {
                    let committed = self.resolve_composing_commit_text();
                    let raw = self.raw_preedit.clone();
                    self.commit_to_engine(&raw, &committed);
                    self.last_commit = Some(LastCommitRecord {
                        raw_preedit: raw,
                        committed_text: committed.clone(),
                        bunsetsu: Vec::new(),
                        focused_bunsetsu: 0,
                    });
                    self.clear_preedit_state();
                    self.phase = ImePhase::Composing;
                    self.apply_default_forced_input_override();
                    self.cursor_char_idx = 0;
                    self.insert_char_at_cursor(c);
                    self.update_composing_preview();
                    ImeOutcome::Committed {
                        text: committed,
                        view: self.view(),
                    }
                } else {
                    self.insert_char_at_cursor(c);
                    self.update_composing_preview();
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::KanaChar(c) => {
                self.resolve_trailing_n_in_preview = false;
                if matches!(c, '゛' | '\u{3099}' | '゜' | '\u{309A}')
                    && self.try_combine_dakuten_at_cursor(c)
                {
                    self.update_composing_preview();
                    return ImeOutcome::Updated(self.view());
                }
                if self.raw_preedit.len() + c.len_utf8() > MAX_PREEDIT_BYTES {
                    let committed = self.resolve_composing_commit_text();
                    let raw = self.raw_preedit.clone();
                    self.commit_to_engine(&raw, &committed);
                    self.last_commit = Some(LastCommitRecord {
                        raw_preedit: raw,
                        committed_text: committed.clone(),
                        bunsetsu: Vec::new(),
                        focused_bunsetsu: 0,
                    });
                    self.clear_preedit_state();
                    self.phase = ImePhase::Composing;
                    self.apply_default_forced_input_override();
                    self.cursor_char_idx = 0;
                    self.insert_char_at_cursor(c);
                    self.update_composing_preview();
                    ImeOutcome::Committed {
                        text: committed,
                        view: self.view(),
                    }
                } else {
                    self.insert_char_at_cursor(c);
                    self.update_composing_preview();
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::Char(' ') => self.handle_composing(KeyInput::Space),
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Left => {
                self.cursor_char_idx = self.cursor_char_idx.saturating_sub(1);
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Right => {
                let len = self.raw_preedit.chars().count();
                self.cursor_char_idx = (self.cursor_char_idx + 1).min(len);
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Home => {
                self.cursor_char_idx = 0;
                ImeOutcome::Updated(self.view())
            }
            KeyInput::End => {
                self.cursor_char_idx = self.raw_preedit.chars().count();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Delete => {
                self.resolve_trailing_n_in_preview = false;
                if self.remove_char_at_cursor() {
                    if self.raw_preedit.is_empty() {
                        self.clear_preedit_state();
                    } else {
                        self.update_composing_preview();
                    }
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Up => {
                if self.is_prediction && !self.candidates.is_empty() {
                    self.enter_selecting_predictions(self.candidates.len() - 1)
                } else {
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::Down => {
                if self.is_prediction && !self.candidates.is_empty() {
                    self.enter_selecting_predictions(0)
                } else {
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::Space => {
                // If dynamic special conversion matches (e.g. `=1+2`, `U+3042`, `100-0001`),
                // open selection immediately instead of treating Space as English continuation.
                let has_special = self.config.special_convert_enabled && {
                    let seg = self.segment_current_preedit();
                    !special_convert::special_candidates(
                        &self.raw_preedit,
                        &seg.mixed_yomi_convert,
                        self.tz_offset_secs,
                    )
                    .is_empty()
                };
                // Mode-less or forced English continuation: when `ForceAscii` / `ForceFullAscii` is
                // active or the trailing span is an auto-detected English word/phrase (`I`, `git`,
                // `I want`), `Space` appends `' '` directly so English sentences continue seamlessly!
                let append_ascii_space = !has_special
                    && (matches!(
                        self.preedit_override,
                        PreeditOverride::ForceAscii(_) | PreeditOverride::ForceFullAscii(_)
                    ) || (self.preedit_override == PreeditOverride::Auto
                        && self.config.auto_jpen
                        && self.ends_with_english));
                if append_ascii_space {
                    if self.raw_preedit.len() + 1 > MAX_PREEDIT_BYTES {
                        let base_committed = self.resolve_composing_commit_text();
                        let raw = self.raw_preedit.clone();
                        self.commit_to_engine(&raw, &base_committed);
                        let mut committed = base_committed;
                        committed.push(' ');
                        self.last_commit = Some(LastCommitRecord {
                            raw_preedit: raw,
                            committed_text: committed.clone(),
                            bunsetsu: Vec::new(),
                            focused_bunsetsu: 0,
                        });
                        self.clear_preedit_state();
                        return ImeOutcome::Committed {
                            text: committed,
                            view: self.view(),
                        };
                    }
                    self.insert_char_at_cursor(' ');
                    self.update_composing_preview();
                    return ImeOutcome::Updated(self.view());
                }
                self.enter_selecting_at_first()
            }
            KeyInput::ShiftSpace => self.enter_selecting_at_first(),
            KeyInput::Tab => {
                if self.is_prediction && !self.candidates.is_empty() {
                    self.enter_selecting_predictions(0)
                } else {
                    self.enter_selecting_at_first()
                }
            }
            KeyInput::CommitHiragana
            | KeyInput::CommitKatakana
            | KeyInput::CommitHalfKatakana
            | KeyInput::CommitFullAscii
            | KeyInput::CommitAscii => self.commit_forced_mode_immediately(key),
            KeyInput::TogglePreeditLang => self.toggle_composing_language(),
            KeyInput::ForceJapanese => self.apply_force_japanese_in_composing(),
            KeyInput::F6 | KeyInput::F7 | KeyInput::F8 | KeyInput::F9 | KeyInput::F10 => {
                self.apply_forced_conversion_in_composing(key)
            }
            KeyInput::CandidateIndex(idx) => {
                if self.is_prediction && idx < self.candidates.len() {
                    let chosen = self.candidates[idx].clone();
                    let raw = self.raw_preedit.clone();
                    self.commit_to_engine(&raw, &chosen);
                    self.last_commit = Some(LastCommitRecord {
                        raw_preedit: raw,
                        committed_text: chosen.clone(),
                        bunsetsu: Vec::new(),
                        focused_bunsetsu: 0,
                    });
                    self.clear_preedit_state();
                    return ImeOutcome::Committed {
                        text: chosen,
                        view: self.view(),
                    };
                }
                self.populate_selecting_candidates();
                self.commit_candidate_at(idx)
            }
            KeyInput::Backspace => {
                self.resolve_trailing_n_in_preview = false;
                if self.remove_char_before_cursor() {
                    if self.raw_preedit.is_empty() {
                        self.clear_preedit_state();
                    } else {
                        self.update_composing_preview();
                    }
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Enter => {
                let chosen = self.resolve_composing_commit_text();
                let raw = self.raw_preedit.clone();
                self.commit_to_engine(&raw, &chosen);
                self.last_commit = Some(LastCommitRecord {
                    raw_preedit: raw,
                    committed_text: chosen.clone(),
                    bunsetsu: Vec::new(),
                    focused_bunsetsu: 0,
                });
                self.clear_preedit_state();
                ImeOutcome::Committed {
                    text: chosen,
                    view: self.view(),
                }
            }
            KeyInput::Escape => {
                // Step-back Escape:
                // 1) If an explicit forced transliteration override (`ForceAscii`, `ForceKatakana`, etc.)
                //    is active, 1st Escape steps back to Hiragana lock (or cancels if already raw ASCII);
                // 2) Else if Live Conversion displays Kanji differing from Hiragana reading,
                //    1st Escape steps back to Hiragana lock;
                // 3) Next Escape cancels composition to Idle cleanly!
                if matches!(
                    self.preedit_override,
                    PreeditOverride::ForceAscii(_) | PreeditOverride::ForceFullAscii(_)
                ) {
                    self.clear_preedit_state();
                    return ImeOutcome::Cancelled(self.view());
                }
                if self.preedit_override != PreeditOverride::Auto {
                    self.preedit_override = PreeditOverride::Auto;
                    self.hiragana_locked = true;
                    self.invalidate_caches();
                    self.update_composing_preview();
                    return ImeOutcome::Updated(self.view());
                }
                let seg = self.segment_current_preedit();
                if !self.hiragana_locked && self.display_preedit != seg.mixed_yomi_live {
                    self.hiragana_locked = true;
                    self.update_composing_preview();
                    ImeOutcome::Updated(self.view())
                } else {
                    self.clear_preedit_state();
                    ImeOutcome::Cancelled(self.view())
                }
            }
            KeyInput::PageUp
            | KeyInput::PageDown
            | KeyInput::ShiftLeft
            | KeyInput::ShiftRight
            | KeyInput::PartialCommit
            | KeyInput::UndoCommit
            | KeyInput::DeleteHistory => ImeOutcome::Updated(self.view()),
        }
    }

    fn handle_selecting(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                let committed = self.commit_current_selection();
                self.phase = ImePhase::Composing;
                self.resolve_trailing_n_in_preview = false;
                self.apply_default_forced_input_override();
                self.cursor_char_idx = 0;
                self.insert_char_at_cursor(c);
                self.update_composing_preview();
                ImeOutcome::Committed {
                    text: committed,
                    view: self.view(),
                }
            }
            KeyInput::KanaChar(c) => {
                let committed = self.commit_current_selection();
                self.phase = ImePhase::Composing;
                self.resolve_trailing_n_in_preview = false;
                self.apply_default_forced_input_override();
                self.cursor_char_idx = 0;
                self.insert_char_at_cursor(c);
                self.update_composing_preview();
                ImeOutcome::Committed {
                    text: committed,
                    view: self.view(),
                }
            }
            KeyInput::Char(' ') => self.handle_selecting(KeyInput::Space),
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Space | KeyInput::Tab | KeyInput::Down => {
                self.cycle_focused_candidate(1);
                ImeOutcome::Updated(self.view())
            }
            KeyInput::ShiftSpace | KeyInput::Up => {
                self.cycle_focused_candidate(-1);
                ImeOutcome::Updated(self.view())
            }
            KeyInput::PageDown => {
                if !self.bunsetsu.is_empty() {
                    let page = self.page_size();
                    let clause = &mut self.bunsetsu[self.focused_bunsetsu];
                    if !clause.candidates.is_empty() {
                        clause.selected_idx =
                            (clause.selected_idx + page).min(clause.candidates.len() - 1);
                    }
                    self.sync_from_bunsetsu();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::PageUp => {
                if !self.bunsetsu.is_empty() {
                    let page = self.page_size();
                    let clause = &mut self.bunsetsu[self.focused_bunsetsu];
                    clause.selected_idx = clause.selected_idx.saturating_sub(page);
                    self.sync_from_bunsetsu();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Left => {
                if self.focused_bunsetsu > 0 {
                    self.focused_bunsetsu -= 1;
                    self.sync_from_bunsetsu();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Right => {
                if self.focused_bunsetsu + 1 < self.bunsetsu.len() {
                    self.focused_bunsetsu += 1;
                    self.sync_from_bunsetsu();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Home => {
                if !self.bunsetsu.is_empty() {
                    self.focused_bunsetsu = 0;
                    self.sync_from_bunsetsu();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::End => {
                if !self.bunsetsu.is_empty() {
                    self.focused_bunsetsu = self.bunsetsu.len() - 1;
                    self.sync_from_bunsetsu();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::ShiftLeft => {
                self.resize_focused_bunsetsu(-1);
                ImeOutcome::Updated(self.view())
            }
            KeyInput::ShiftRight => {
                self.resize_focused_bunsetsu(1);
                ImeOutcome::Updated(self.view())
            }
            KeyInput::PartialCommit => self.commit_partial_up_to_focused(),
            KeyInput::DeleteHistory => self.delete_focused_candidate_history(),
            KeyInput::CommitHiragana
            | KeyInput::CommitKatakana
            | KeyInput::CommitHalfKatakana
            | KeyInput::CommitFullAscii
            | KeyInput::CommitAscii => self.commit_forced_mode_immediately(key),
            KeyInput::TogglePreeditLang => {
                self.phase = ImePhase::Composing;
                self.bunsetsu.clear();
                self.focused_bunsetsu = 0;
                self.is_prediction = false;
                self.toggle_composing_language()
            }
            KeyInput::ForceJapanese => {
                if self.preedit_override != PreeditOverride::ForceJapanese || self.is_prediction {
                    self.preedit_override = PreeditOverride::ForceJapanese;
                    self.hiragana_locked = false;
                    self.is_prediction = false;
                    self.invalidate_caches();
                    self.populate_selecting_candidates();
                    self.selected_idx = 0;
                    if let Some(c) = self.bunsetsu.get_mut(self.focused_bunsetsu) {
                        c.selected_idx = 0;
                    }
                    self.sync_from_bunsetsu();
                } else {
                    self.cycle_focused_candidate(1);
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::F6 | KeyInput::F7 | KeyInput::F8 | KeyInput::F9 | KeyInput::F10 => {
                self.apply_transliteration_in_selecting(key)
            }
            KeyInput::CandidateIndex(idx) => {
                if self.bunsetsu.len() > 1 && self.focused_bunsetsu + 1 < self.bunsetsu.len() {
                    if let Some(clause) = self.bunsetsu.get_mut(self.focused_bunsetsu)
                        && idx < clause.candidates.len()
                    {
                        clause.selected_idx = idx;
                        self.focused_bunsetsu += 1;
                        self.sync_from_bunsetsu();
                    }
                    ImeOutcome::Updated(self.view())
                } else {
                    self.commit_candidate_at(idx)
                }
            }
            KeyInput::Backspace => {
                self.phase = ImePhase::Composing;
                self.bunsetsu.clear();
                self.focused_bunsetsu = 0;
                self.is_prediction = false;
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Enter => {
                let text = self.commit_current_selection();
                ImeOutcome::Committed {
                    text,
                    view: self.view(),
                }
            }
            KeyInput::Escape => {
                // First Escape from Selecting returns to Hiragana-locked Composing without losing typed keys!
                self.phase = ImePhase::Composing;
                self.bunsetsu.clear();
                self.focused_bunsetsu = 0;
                self.is_prediction = false;
                self.hiragana_locked = true;
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Delete | KeyInput::UndoCommit => ImeOutcome::Updated(self.view()),
        }
    }

    fn cycle_focused_candidate(&mut self, delta: isize) {
        if let Some(clause) = self.bunsetsu.get_mut(self.focused_bunsetsu) {
            let len = clause.candidates.len();
            if len > 0 {
                let next = if delta >= 0 {
                    (clause.selected_idx + (delta as usize)) % len
                } else {
                    let back = (-delta as usize) % len;
                    (clause.selected_idx + len - back) % len
                };
                clause.selected_idx = next;
            }
            self.sync_from_bunsetsu();
        } else if !self.candidates.is_empty() {
            let len = self.candidates.len();
            self.selected_idx = if delta >= 0 {
                (self.selected_idx + (delta as usize)) % len
            } else {
                let back = (-delta as usize) % len;
                (self.selected_idx + len - back) % len
            };
            self.sync_display_preedit();
        }
    }

    fn resize_focused_bunsetsu(&mut self, delta: isize) {
        if self.bunsetsu.is_empty() || self.is_prediction {
            return;
        }
        let idx = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
        let cur_reading = self.bunsetsu[idx].reading.clone();
        let cur_chars = cur_reading.chars().count();

        let (new_cur, new_rest) = if delta < 0 {
            if cur_chars <= 1 {
                return;
            }
            let mut chars = cur_reading.char_indices();
            let (last_byte, last_ch) = match chars.next_back() {
                Some(pair) => pair,
                None => return,
            };
            let head = cur_reading[..last_byte].to_string();
            let mut rest = String::with_capacity(last_ch.len_utf8() + 32);
            rest.push(last_ch);
            for b in &self.bunsetsu[(idx + 1)..] {
                rest.push_str(&b.reading);
            }
            (head, rest)
        } else {
            if idx + 1 >= self.bunsetsu.len() {
                return;
            }
            let mut rest_all = String::new();
            for b in &self.bunsetsu[(idx + 1)..] {
                rest_all.push_str(&b.reading);
            }
            let mut it = rest_all.chars();
            let Some(moved_ch) = it.next() else {
                return;
            };
            let rest_after = it.as_str().to_string();
            let mut head = cur_reading;
            head.push(moved_ch);
            (head, rest_after)
        };

        let cur_raw = romaji_fallback::hiragana_to_canonical_romaji(&new_cur);
        let new_cur_clause = self.build_clause_for_reading(&new_cur, &cur_raw, false);

        self.bunsetsu.truncate(idx);
        self.bunsetsu.push(new_cur_clause);

        if !new_rest.is_empty() {
            let tail_parts = if let Some(ref dict) = self.dict {
                let expanded = self.user_lexicon.expanded_spans();
                let parts = dict.segment_reading_into_bunsetsu(&new_rest, &expanded);
                if parts.is_empty() {
                    vec![new_rest]
                } else {
                    parts
                }
            } else {
                vec![new_rest]
            };
            for part in tail_parts {
                let part_raw = romaji_fallback::hiragana_to_canonical_romaji(&part);
                let clause = self.build_clause_for_reading(&part, &part_raw, false);
                self.bunsetsu.push(clause);
            }
        }
        self.focused_bunsetsu = idx.min(self.bunsetsu.len().saturating_sub(1));
        self.sync_from_bunsetsu();
    }

    fn commit_partial_up_to_focused(&mut self) -> ImeOutcome {
        if self.bunsetsu.is_empty() {
            let text = self.commit_current_selection();
            return ImeOutcome::Committed {
                text,
                view: self.view(),
            };
        }
        let end = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
        let committed_clauses: Vec<BunsetsuClause> = self.bunsetsu.drain(..=end).collect();
        let committed_text: String = committed_clauses
            .iter()
            .map(BunsetsuClause::selected_surface)
            .collect();
        let committed_raw: String = if self.bunsetsu.is_empty() {
            self.raw_preedit.clone()
        } else {
            committed_clauses
                .iter()
                .map(|c| {
                    if !c.raw_slice.is_empty() {
                        c.raw_slice.as_str()
                    } else {
                        c.reading.as_str()
                    }
                })
                .collect()
        };
        for c in &committed_clauses {
            let key = if !c.raw_slice.is_empty() {
                c.raw_slice.as_str()
            } else {
                c.reading.as_str()
            };
            self.commit_to_engine_with_reading(key, &c.reading, c.selected_surface());
        }
        self.last_commit = Some(LastCommitRecord {
            raw_preedit: committed_raw,
            committed_text: committed_text.clone(),
            bunsetsu: committed_clauses,
            focused_bunsetsu: 0,
        });

        if self.bunsetsu.is_empty() {
            self.clear_preedit_state();
        } else {
            self.focused_bunsetsu = 0;
            self.raw_preedit = self
                .bunsetsu
                .iter()
                .map(|c| {
                    if !c.raw_slice.is_empty() {
                        c.raw_slice.as_str()
                    } else {
                        c.reading.as_str()
                    }
                })
                .collect();
            self.cursor_char_idx = self.raw_preedit.chars().count();
            self.phase = ImePhase::Selecting;
            self.sync_from_bunsetsu();
        }
        ImeOutcome::Committed {
            text: committed_text,
            view: self.view(),
        }
    }

    fn delete_focused_candidate_history(&mut self) -> ImeOutcome {
        if self.bunsetsu.is_empty() {
            return ImeOutcome::Updated(self.view());
        }
        let f_idx = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
        let (reading, raw_slice, surface, sel_idx) = {
            let clause = &self.bunsetsu[f_idx];
            let Some(surf) = clause.candidates.get(clause.selected_idx).cloned() else {
                return ImeOutcome::Updated(self.view());
            };
            (
                clause.reading.clone(),
                clause.raw_slice.clone(),
                surf,
                clause.selected_idx,
            )
        };
        let is_single = self.bunsetsu.len() == 1;
        let full_raw = self.raw_preedit.clone();

        let _ = self.delete_candidate_history(&reading, &surface);
        if !raw_slice.is_empty() && raw_slice != reading {
            let _ = self.delete_candidate_history(&raw_slice, &surface);
        }
        if is_single && !full_raw.is_empty() && full_raw != reading && full_raw != raw_slice {
            let _ = self.delete_candidate_history(&full_raw, &surface);
        }

        let clause = &mut self.bunsetsu[f_idx];
        if sel_idx < clause.candidates.len() {
            clause.candidates.remove(sel_idx);
            if sel_idx < clause.annotations.len() {
                clause.annotations.remove(sel_idx);
            }
        }
        if clause.candidates.is_empty() {
            clause.selected_idx = 0;
        } else {
            clause.selected_idx = sel_idx.min(clause.candidates.len() - 1);
        }
        self.sync_from_bunsetsu();
        ImeOutcome::Updated(self.view())
    }

    fn enter_selecting_predictions(&mut self, initial_idx: usize) -> ImeOutcome {
        self.phase = ImePhase::Selecting;
        let reading = self.prediction_reading_key();
        let idx = initial_idx.min(self.candidates.len().saturating_sub(1));
        self.bunsetsu = vec![BunsetsuClause {
            reading,
            raw_slice: self.raw_preedit.clone(),
            candidates: self.candidates.clone(),
            annotations: self.candidate_annotations.clone(),
            selected_idx: idx,
        }];
        self.focused_bunsetsu = 0;
        self.is_prediction = true;
        self.sync_from_bunsetsu();
        ImeOutcome::Updated(self.view())
    }

    fn enter_selecting_at_first(&mut self) -> ImeOutcome {
        self.phase = ImePhase::Selecting;
        self.is_prediction = false;
        self.focused_bunsetsu = 0;
        self.populate_selecting_candidates();
        if let Some(c) = self.bunsetsu.get_mut(0) {
            c.selected_idx = 0;
        }
        self.selected_idx = 0;
        self.sync_from_bunsetsu();
        ImeOutcome::Updated(self.view())
    }

    fn commit_forced_mode_immediately(&mut self, key: KeyInput) -> ImeOutcome {
        if self.raw_preedit.is_empty() {
            return ImeOutcome::PassThrough;
        }
        let chosen = match key {
            KeyInput::CommitHiragana => {
                self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true)
            }
            KeyInput::CommitKatakana => {
                let h =
                    self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true);
                jpen_segmenter::to_fullwidth_katakana(&h)
            }
            KeyInput::CommitHalfKatakana => {
                let h =
                    self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true);
                jpen_segmenter::to_halfwidth_katakana(&h)
            }
            KeyInput::CommitFullAscii => {
                let ascii = match self.preedit_override {
                    PreeditOverride::ForceFullAscii(cycle) => cycle.apply(&self.raw_preedit),
                    _ => self.raw_preedit.clone(),
                };
                jpen_segmenter::to_fullwidth_ascii(&ascii)
            }
            KeyInput::CommitAscii => match self.preedit_override {
                PreeditOverride::ForceAscii(cycle) => cycle.apply(&self.raw_preedit),
                _ => self.raw_preedit.clone(),
            },
            _ => return ImeOutcome::PassThrough,
        };
        let raw = self.raw_preedit.clone();
        self.commit_to_engine(&raw, &chosen);
        self.last_commit = Some(LastCommitRecord {
            raw_preedit: raw,
            committed_text: chosen.clone(),
            bunsetsu: Vec::new(),
            focused_bunsetsu: 0,
        });
        self.clear_preedit_state();
        ImeOutcome::Committed {
            text: chosen,
            view: self.view(),
        }
    }

    /// Sticky Meltype / MS-IME forced conversion during `Composing`:
    /// - `F6` / `Ctrl+J` / `Ctrl+U`: locks active preedit to pure Hiragana (`強制かな変換`),
    ///   staying in `Composing` so subsequent keys continue in Hiragana!
    /// - `F7` / `Ctrl+K` / `Ctrl+I`: locks active preedit to Full-width Katakana (`強制カタカナ`).
    /// - `F8` / `Ctrl+O`: locks active preedit to Half-width Katakana (`強制半角ｶﾀｶﾅ`).
    /// - `F9` / `Ctrl+L` / `Ctrl+P`: locks active preedit to Full-width Alphanumeric (`強制全角英数`,
    ///   repeated presses cycle `as-typed -> UPPER -> Title`!).
    /// - `F10` / `無変換` / `Ctrl+;` / `Ctrl+T`: locks active preedit to Half-width ASCII (`強制英字変換`,
    ///   repeated presses cycle `as-typed -> UPPER -> Title`!).
    fn apply_forced_conversion_in_composing(&mut self, key: KeyInput) -> ImeOutcome {
        if self.raw_preedit.is_empty() {
            return ImeOutcome::PassThrough;
        }
        let raw_is_all_lower = self
            .raw_preedit
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .all(|c| c.is_ascii_lowercase());

        self.preedit_override = match key {
            KeyInput::F6 => {
                self.hiragana_locked = true;
                self.resolve_trailing_n_in_preview = true;
                PreeditOverride::ForceHiragana
            }
            KeyInput::F7 => {
                self.resolve_trailing_n_in_preview = true;
                PreeditOverride::ForceKatakana
            }
            KeyInput::F8 => {
                self.resolve_trailing_n_in_preview = true;
                PreeditOverride::ForceHalfKatakana
            }
            KeyInput::F9 => match self.preedit_override {
                PreeditOverride::ForceFullAscii(cycle) => {
                    PreeditOverride::ForceFullAscii(cycle.next(raw_is_all_lower))
                }
                _ => PreeditOverride::ForceFullAscii(AsciiCaseCycle::AsTyped),
            },
            KeyInput::F10 => match self.preedit_override {
                PreeditOverride::ForceAscii(cycle) => {
                    PreeditOverride::ForceAscii(cycle.next(raw_is_all_lower))
                }
                _ => PreeditOverride::ForceAscii(AsciiCaseCycle::AsTyped),
            },
            _ => return ImeOutcome::Updated(self.view()),
        };
        self.invalidate_caches();
        self.update_composing_preview();
        ImeOutcome::Updated(self.view())
    }

    /// Mid-composition `半角/全角` (`Alt+~`) toggle: flips the active preedit between
    /// Japanese (`ForceJapanese`) and Raw Half-width English (`ForceAscii`) without cancelling
    /// the composition or turning off the IME globally!
    fn toggle_composing_language(&mut self) -> ImeOutcome {
        if self.raw_preedit.is_empty() {
            return ImeOutcome::PassThrough;
        }
        let currently_ascii = matches!(
            self.preedit_override,
            PreeditOverride::ForceAscii(_) | PreeditOverride::ForceFullAscii(_)
        ) || (self.preedit_override == PreeditOverride::Auto
            && (self.is_all_english || self.display_preedit == self.raw_preedit));
        if currently_ascii {
            self.preedit_override = PreeditOverride::ForceJapanese;
            self.hiragana_locked = false;
        } else {
            self.preedit_override = PreeditOverride::ForceAscii(AsciiCaseCycle::AsTyped);
            self.hiragana_locked = false;
        }
        self.invalidate_caches();
        self.update_composing_preview();
        ImeOutcome::Updated(self.view())
    }

    /// `変換` (`VK_CONVERT`) during `Composing`:
    /// - If English auto-detection or an ASCII/Kana override was active (e.g. `"open"`, `"main"`),
    ///   1st press forces Japanese interpretation (`ForceJapanese`) and updates live conversion!
    /// - If already showing Japanese, opens the `Selecting` candidate popup for Japanese candidates!
    fn apply_force_japanese_in_composing(&mut self) -> ImeOutcome {
        if self.raw_preedit.is_empty() {
            return ImeOutcome::PassThrough;
        }
        let was_non_japanese = matches!(
            self.preedit_override,
            PreeditOverride::ForceAscii(_)
                | PreeditOverride::ForceFullAscii(_)
                | PreeditOverride::ForceHiragana
                | PreeditOverride::ForceKatakana
                | PreeditOverride::ForceHalfKatakana
        ) || (self.preedit_override == PreeditOverride::Auto
            && self.is_all_english);

        self.preedit_override = PreeditOverride::ForceJapanese;
        self.hiragana_locked = false;
        self.invalidate_caches();
        if was_non_japanese && self.config.live_conversion {
            self.update_composing_preview();
            ImeOutcome::Updated(self.view())
        } else {
            self.enter_selecting_at_first()
        }
    }

    fn apply_transliteration_in_selecting(&mut self, key: KeyInput) -> ImeOutcome {
        if self.raw_preedit.is_empty() {
            return ImeOutcome::PassThrough;
        }

        // Multi-bunsetsu mode: transliterate ONLY the focused bunsetsu!
        if self.bunsetsu.len() > 1 {
            let f_idx = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
            let clause_reading = self.bunsetsu[f_idx].reading.clone();
            let clause_raw = if !self.bunsetsu[f_idx].raw_slice.is_empty()
                && self.bunsetsu[f_idx].raw_slice.is_ascii()
            {
                self.bunsetsu[f_idx].raw_slice.clone()
            } else {
                romaji_fallback::hiragana_to_canonical_romaji(&clause_reading)
            };
            let raw_is_all_lower = clause_raw
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .all(|c| c.is_ascii_lowercase());
            let target = match key {
                KeyInput::F6 => {
                    self.preedit_override = PreeditOverride::ForceHiragana;
                    clause_reading.clone()
                }
                KeyInput::F7 => {
                    self.preedit_override = PreeditOverride::ForceKatakana;
                    jpen_segmenter::to_fullwidth_katakana(&clause_reading)
                }
                KeyInput::F8 => {
                    self.preedit_override = PreeditOverride::ForceHalfKatakana;
                    jpen_segmenter::to_halfwidth_katakana(&clause_reading)
                }
                KeyInput::F9 => {
                    let next_cycle = match self.preedit_override {
                        PreeditOverride::ForceFullAscii(c) => c.next(raw_is_all_lower),
                        _ => AsciiCaseCycle::AsTyped,
                    };
                    self.preedit_override = PreeditOverride::ForceFullAscii(next_cycle);
                    jpen_segmenter::to_fullwidth_ascii(&next_cycle.apply(&clause_raw))
                }
                KeyInput::F10 => {
                    let next_cycle = match self.preedit_override {
                        PreeditOverride::ForceAscii(c) => c.next(raw_is_all_lower),
                        _ => AsciiCaseCycle::AsTyped,
                    };
                    self.preedit_override = PreeditOverride::ForceAscii(next_cycle);
                    next_cycle.apply(&clause_raw)
                }
                _ => return ImeOutcome::Updated(self.view()),
            };
            let note = self.annotate_single_candidate(&clause_reading, &target, &[], None);
            let clause = &mut self.bunsetsu[f_idx];
            if let Some(pos) = clause.candidates.iter().position(|c| *c == target) {
                clause.selected_idx = pos;
            } else {
                clause.candidates.insert(0, target);
                clause.annotations.insert(0, note);
                clause.selected_idx = 0;
            }
            self.sync_from_bunsetsu();
            return ImeOutcome::Updated(self.view());
        }

        // Single-bunsetsu mode: transliterate the entire preedit.
        let raw_is_all_lower = self
            .raw_preedit
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .all(|c| c.is_ascii_lowercase());
        let full_hira =
            self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true);
        let target = match key {
            KeyInput::F6 => {
                self.hiragana_locked = true;
                self.resolve_trailing_n_in_preview = true;
                self.preedit_override = PreeditOverride::ForceHiragana;
                full_hira
            }
            KeyInput::F7 => {
                self.resolve_trailing_n_in_preview = true;
                self.preedit_override = PreeditOverride::ForceKatakana;
                jpen_segmenter::to_fullwidth_katakana(&full_hira)
            }
            KeyInput::F8 => {
                self.resolve_trailing_n_in_preview = true;
                self.preedit_override = PreeditOverride::ForceHalfKatakana;
                jpen_segmenter::to_halfwidth_katakana(&full_hira)
            }
            KeyInput::F9 => {
                let next_cycle = match self.preedit_override {
                    PreeditOverride::ForceFullAscii(c) => c.next(raw_is_all_lower),
                    _ => AsciiCaseCycle::AsTyped,
                };
                self.preedit_override = PreeditOverride::ForceFullAscii(next_cycle);
                jpen_segmenter::to_fullwidth_ascii(&next_cycle.apply(&self.raw_preedit))
            }
            KeyInput::F10 => {
                let next_cycle = match self.preedit_override {
                    PreeditOverride::ForceAscii(c) => c.next(raw_is_all_lower),
                    _ => AsciiCaseCycle::AsTyped,
                };
                self.preedit_override = PreeditOverride::ForceAscii(next_cycle);
                next_cycle.apply(&self.raw_preedit)
            }
            _ => return ImeOutcome::Updated(self.view()),
        };

        self.phase = ImePhase::Selecting;
        self.is_prediction = false;
        self.populate_selecting_candidates();
        if self.bunsetsu.is_empty() {
            return ImeOutcome::Updated(self.view());
        }
        let reading = self.bunsetsu[0].reading.clone();
        let note = self.annotate_single_candidate(&reading, &target, &[], None);
        let clause = &mut self.bunsetsu[0];
        if let Some(existing_pos) = clause.candidates.iter().position(|c| *c == target) {
            clause.selected_idx = existing_pos;
        } else {
            clause.candidates.insert(0, target);
            clause.annotations.insert(0, note);
            clause.selected_idx = 0;
        }
        self.focused_bunsetsu = 0;
        self.sync_from_bunsetsu();
        ImeOutcome::Updated(self.view())
    }

    fn lookup_zbt_lang_pref(&self, lower_word: &str) -> Option<LearnedLangPref> {
        if let Some(top_surface) = self.user_lexicon.lookup_by_raw(lower_word).first() {
            if top_surface.eq_ignore_ascii_case(lower_word) {
                return Some(LearnedLangPref::English);
            }
            let hira = self.romaji_to_hira_configured(lower_word, true);
            if !top_surface.is_ascii()
                || (!hira.is_empty() && !hira.chars().any(|c| c.is_ascii_alphabetic()))
            {
                return Some(LearnedLangPref::Japanese);
            }
        }
        let hits = self.engine.lookup_episodic(lower_word.as_bytes());
        let (top_surface, _) = hits.first()?;
        if top_surface.eq_ignore_ascii_case(lower_word) {
            Some(LearnedLangPref::English)
        } else if !top_surface.is_ascii() {
            Some(LearnedLangPref::Japanese)
        } else {
            None
        }
    }

    fn segment_current_preedit(&self) -> SegmentedInput {
        self.segment_raw(&self.raw_preedit)
    }

    fn segment_raw(&self, raw: &str) -> SegmentedInput {
        if raw.is_empty() {
            return SegmentedInput {
                spans: Vec::new(),
                mixed_yomi_live: String::new(),
                mixed_yomi_convert: String::new(),
                stable_convert_prefix: String::new(),
                pending_romaji_tail: String::new(),
                ends_with_english: false,
                is_all_english: false,
                has_shorthand: false,
                japanese_mora_count: 0,
            };
        }

        let dict_ref = self.dict.as_deref();
        let use_auto_jpen = self.config.auto_jpen
            && !matches!(
                self.preedit_override,
                PreeditOverride::ForceHiragana
                    | PreeditOverride::ForceKatakana
                    | PreeditOverride::ForceHalfKatakana
                    | PreeditOverride::ForceJapanese
            );

        // Non-ASCII input (e.g. JIS Kana `KanaChar` or mixed Japanese text): avoid byte-level ASCII Viterbi!
        // Also guard against `segment_mixed_input`'s O(n^3) DP when `auto_jpen` runs on > 192-byte preedits.
        const MAX_EXACT_SEGMENTER_BYTES: usize = 192;
        if use_auto_jpen && raw.is_ascii() && raw.len() > MAX_EXACT_SEGMENTER_BYTES {
            if let Some(space_pos) = raw.find(' ') {
                let head = &raw[..space_pos];
                let head_is_en = !head.is_empty()
                    && segment_mixed_input(head, dict_ref, true, |w| {
                        self.lookup_zbt_lang_pref(w)
                    })
                    .is_all_english;
                if head_is_en || self.ends_with_english {
                    return SegmentedInput {
                        spans: vec![JpEnSpan::English {
                            raw: raw.to_string(),
                        }],
                        mixed_yomi_live: raw.to_string(),
                        mixed_yomi_convert: raw.to_string(),
                        stable_convert_prefix: String::new(),
                        pending_romaji_tail: String::new(),
                        ends_with_english: true,
                        is_all_english: true,
                        has_shorthand: false,
                        japanese_mora_count: 0,
                    };
                }
            }
            let yomi_live = self.romaji_to_hira_configured(raw, false);
            let yomi_convert = self.romaji_to_hira_configured(raw, true);
            let pending_tail = trailing_pending_romaji_tail(&yomi_live).to_string();
            let stable_yomi = if pending_tail.is_empty() {
                yomi_convert.clone()
            } else {
                yomi_live[..yomi_live.len().saturating_sub(pending_tail.len())].to_string()
            };
            let morae = jpen_segmenter::count_japanese_morae(&stable_yomi);
            return SegmentedInput {
                spans: vec![JpEnSpan::Japanese {
                    raw: raw.to_string(),
                    yomi_live: yomi_live.clone(),
                    yomi_convert: yomi_convert.clone(),
                    stable_yomi: stable_yomi.clone(),
                    pending_tail: pending_tail.clone(),
                }],
                mixed_yomi_live: yomi_live,
                mixed_yomi_convert: yomi_convert,
                stable_convert_prefix: stable_yomi,
                pending_romaji_tail: pending_tail,
                ends_with_english: false,
                is_all_english: false,
                has_shorthand: false,
                japanese_mora_count: morae,
            };
        }

        if !raw.is_ascii() || !self.custom_romaji.is_empty() {
            let yomi_live = self.romaji_to_hira_configured(raw, false);
            let yomi_convert = self.romaji_to_hira_configured(raw, true);
            let pending_tail = trailing_pending_romaji_tail(&yomi_live).to_string();
            let stable_yomi = if pending_tail.is_empty() {
                yomi_convert.clone()
            } else {
                yomi_live[..yomi_live.len().saturating_sub(pending_tail.len())].to_string()
            };
            let morae = jpen_segmenter::count_japanese_morae(&stable_yomi);
            return SegmentedInput {
                spans: vec![JpEnSpan::Japanese {
                    raw: raw.to_string(),
                    yomi_live: yomi_live.clone(),
                    yomi_convert: yomi_convert.clone(),
                    stable_yomi: stable_yomi.clone(),
                    pending_tail: pending_tail.clone(),
                }],
                mixed_yomi_live: yomi_live,
                mixed_yomi_convert: yomi_convert,
                stable_convert_prefix: stable_yomi,
                pending_romaji_tail: pending_tail,
                ends_with_english: false,
                is_all_english: false,
                has_shorthand: false,
                japanese_mora_count: morae,
            };
        }

        let has_learned = !self.user_lexicon.is_empty() || self.engine.stats().zbt_updates > 0;
        let mut lang_cache: std::collections::HashMap<String, Option<LearnedLangPref>> =
            std::collections::HashMap::new();
        let mut seg = segment_mixed_input(raw, dict_ref, use_auto_jpen, |w| {
            if !has_learned || w.len() > 64 {
                return None;
            }
            if let Some(&cached) = lang_cache.get(w) {
                return cached;
            }
            let pref = self.lookup_zbt_lang_pref(w);
            lang_cache.insert(w.to_string(), pref);
            pref
        });
        if self.config.punctuation_style != PunctuationStyle::ToutenKuten && !seg.is_all_english {
            let p = self.config.punctuation_style;
            for span in &mut seg.spans {
                if let JpEnSpan::Japanese {
                    yomi_live,
                    yomi_convert,
                    stable_yomi,
                    ..
                } = span
                {
                    *yomi_live = apply_punctuation_style(yomi_live, p);
                    *yomi_convert = apply_punctuation_style(yomi_convert, p);
                    *stable_yomi = apply_punctuation_style(stable_yomi, p);
                }
            }
            seg.mixed_yomi_live = apply_punctuation_style(&seg.mixed_yomi_live, p);
            seg.mixed_yomi_convert = apply_punctuation_style(&seg.mixed_yomi_convert, p);
            seg.stable_convert_prefix = apply_punctuation_style(&seg.stable_convert_prefix, p);
        }
        seg
    }

    fn resolve_composing_commit_text(&mut self) -> String {
        match self.preedit_override {
            PreeditOverride::ForceAscii(cycle) => return cycle.apply(&self.raw_preedit),
            PreeditOverride::ForceFullAscii(cycle) => {
                return jpen_segmenter::to_fullwidth_ascii(&cycle.apply(&self.raw_preedit));
            }
            PreeditOverride::ForceHiragana => {
                return self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true);
            }
            PreeditOverride::ForceKatakana => {
                let h =
                    self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true);
                return jpen_segmenter::to_fullwidth_katakana(&h);
            }
            PreeditOverride::ForceHalfKatakana => {
                let h =
                    self.romaji_to_hira_configured(&self.raw_preedit.to_ascii_lowercase(), true);
                return jpen_segmenter::to_halfwidth_katakana(&h);
            }
            PreeditOverride::Auto | PreeditOverride::ForceJapanese => {}
        }

        let seg = self.segment_current_preedit();
        if seg.is_all_english {
            return self.raw_preedit.clone();
        }
        if !self.config.live_conversion || self.hiragana_locked || self.dict.is_none() {
            return seg.mixed_yomi_convert;
        }
        let convert_morae = if seg.has_shorthand {
            seg.japanese_mora_count
        } else {
            jpen_segmenter::count_japanese_morae(&seg.mixed_yomi_convert)
        };
        if convert_morae < 2 {
            return seg.mixed_yomi_convert;
        }
        // WYSIWYG guarantee: if there was no unfinished trailing consonant, commit the exact
        // live-converted surface already displayed on screen!
        if seg.pending_romaji_tail.is_empty() && !self.display_preedit.is_empty() {
            return self.display_preedit.clone();
        }
        // If typing ended on a trailing lone `'n'` (`imasen` -> `いません`, `nihon` -> `日本`),
        // evaluate one final reading-guarded pass with `'n'` resolved to `'ん'`.
        let raw = self.raw_preedit.clone();
        self.compute_ranked_candidates(&raw, 1, true)
            .into_iter()
            .next()
            .unwrap_or(seg.mixed_yomi_convert)
    }

    fn prediction_reading_key(&self) -> String {
        if self.raw_preedit.is_empty() {
            return String::new();
        }
        let seg = self.segment_current_preedit();
        if !seg.stable_convert_prefix.is_empty() {
            seg.stable_convert_prefix
        } else {
            seg.mixed_yomi_convert
        }
    }

    fn populate_predictions(&mut self, seg: &SegmentedInput) {
        self.is_prediction = false;
        self.candidate_annotations.clear();

        if !self.config.prediction_enabled
            || !matches!(
                self.preedit_override,
                PreeditOverride::Auto | PreeditOverride::ForceJapanese
            )
            || seg.is_all_english
            || seg.has_shorthand
        {
            self.candidates.clear();
            push_unique(&mut self.candidates, self.display_preedit.clone());
            self.sync_composing_annotations(&seg.mixed_yomi_convert);
            self.selected_idx = 0;
            return;
        }

        let yomi = if !seg.stable_convert_prefix.is_empty() {
            seg.stable_convert_prefix.as_str()
        } else {
            seg.mixed_yomi_convert.as_str()
        };
        if yomi.chars().count() < 2 || yomi.chars().any(|c| c.is_ascii_alphabetic()) {
            self.candidates.clear();
            push_unique(&mut self.candidates, self.display_preedit.clone());
            self.sync_composing_annotations(yomi);
            self.selected_idx = 0;
            return;
        }

        let raw_prefix = self.raw_preedit.as_str();
        let mut raw_preds: Vec<(String, String, Option<String>)> =
            Vec::with_capacity(MAX_PREDICTION_CANDIDATES);

        // 1. UserHistory prefix predictions
        for (h_read, h_surf) in self
            .user_history
            .lookup_prefix(raw_prefix, yomi, MAX_PREDICTION_CANDIDATES)
        {
            raw_preds.push((h_read, h_surf, Some("[履歴]".to_string())));
        }

        // 2. UserLexicon prefix predictions
        for (u_read, u_surf, u_comment) in self
            .user_lexicon
            .lookup_prefix(raw_prefix, yomi, MAX_PREDICTION_CANDIDATES)
        {
            let note = (!u_comment.is_empty()).then_some(u_comment);
            raw_preds.push((u_read, u_surf, note));
        }

        // 3. ZBT episodic prefix predictions
        for (ep_k, ep_v) in self
            .engine
            .lookup_episodic_prefix(yomi.as_bytes(), MAX_PREDICTION_CANDIDATES)
        {
            raw_preds.push((ep_k, ep_v, Some("[学習]".to_string())));
        }
        if raw_prefix.is_ascii() {
            for (ep_k, ep_v) in self
                .engine
                .lookup_episodic_prefix(raw_prefix.as_bytes(), MAX_PREDICTION_CANDIDATES)
            {
                raw_preds.push((ep_k, ep_v, Some("[学習]".to_string())));
            }
        }

        // 4. Built-in business boilerplate phrases
        for &(trigger_yomi, phrase) in BUILTIN_PREDICTIONS {
            if trigger_yomi.starts_with(yomi) {
                raw_preds.push((
                    trigger_yomi.to_string(),
                    phrase.to_string(),
                    Some("[定型句]".to_string()),
                ));
            }
        }

        // 5. Mozc dictionary prefix predictions
        if let Some(ref dict) = self.dict {
            for (d_read, d_surf) in dict.lookup_prefix_candidates(yomi, MAX_PREDICTION_CANDIDATES) {
                raw_preds.push((d_read, d_surf, None));
            }
        }

        let mut preds: Vec<String> = Vec::with_capacity(MAX_PREDICTION_CANDIDATES);
        let mut notes: Vec<String> = Vec::with_capacity(MAX_PREDICTION_CANDIDATES);
        for (reading, surface, fallback_note) in raw_preds {
            if preds.len() >= MAX_PREDICTION_CANDIDATES {
                break;
            }
            if surface.is_empty()
                || preds.contains(&surface)
                || self.user_lexicon.is_suppressed(&reading, &surface)
            {
                continue;
            }
            let note =
                self.annotate_single_candidate(&reading, &surface, &[], fallback_note.as_deref());
            preds.push(surface);
            notes.push(note);
        }

        if preds.is_empty() {
            self.candidates.clear();
            push_unique(&mut self.candidates, self.display_preedit.clone());
            self.sync_composing_annotations(yomi);
            self.is_prediction = false;
        } else {
            self.candidates = preds;
            self.candidate_annotations = notes;
            self.is_prediction = true;
        }
        self.selected_idx = 0;
    }

    fn sync_composing_annotations(&mut self, reading: &str) {
        self.candidate_annotations.clear();
        for c in &self.candidates {
            let note = self.annotate_single_candidate(reading, c, &[], None);
            self.candidate_annotations.push(note);
        }
    }

    fn update_composing_preview(&mut self) {
        self.bunsetsu.clear();
        self.focused_bunsetsu = 0;
        self.is_prediction = false;

        if self.raw_preedit.is_empty() {
            self.display_preedit.clear();
            self.candidates.clear();
            self.candidate_annotations.clear();
            self.selected_idx = 0;
            self.ends_with_english = false;
            self.is_all_english = false;
            return;
        }

        // Sticky explicit transliteration overrides (`強制英字変換` / `強制かな変換` / `F6`..`F10`)
        match self.preedit_override {
            PreeditOverride::ForceAscii(cycle) => {
                self.ends_with_english = true;
                self.is_all_english = true;
                let cased = cycle.apply(&self.raw_preedit);
                self.display_preedit.clone_from(&cased);
                self.candidates.clear();
                push_unique(&mut self.candidates, cased);
                self.sync_composing_annotations(&self.raw_preedit.clone());
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceFullAscii(cycle) => {
                self.ends_with_english = true;
                self.is_all_english = true;
                let fw = jpen_segmenter::to_fullwidth_ascii(&cycle.apply(&self.raw_preedit));
                self.display_preedit.clone_from(&fw);
                self.candidates.clear();
                push_unique(&mut self.candidates, fw);
                self.sync_composing_annotations(&self.raw_preedit.clone());
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceHiragana => {
                self.ends_with_english = false;
                self.is_all_english = false;
                let lower = self.raw_preedit.to_ascii_lowercase();
                let live_hira = self.preview_hiragana(&lower, self.resolve_trailing_n_in_preview);
                self.display_preedit.clone_from(&live_hira);
                self.candidates.clear();
                push_unique(&mut self.candidates, live_hira.clone());
                self.sync_composing_annotations(&live_hira);
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceKatakana => {
                self.ends_with_english = false;
                self.is_all_english = false;
                let lower = self.raw_preedit.to_ascii_lowercase();
                let live_hira = self.preview_hiragana(&lower, self.resolve_trailing_n_in_preview);
                let live_kata = jpen_segmenter::to_fullwidth_katakana(&live_hira);
                self.display_preedit.clone_from(&live_kata);
                self.candidates.clear();
                push_unique(&mut self.candidates, live_kata);
                self.sync_composing_annotations(&live_hira);
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceHalfKatakana => {
                self.ends_with_english = false;
                self.is_all_english = false;
                let lower = self.raw_preedit.to_ascii_lowercase();
                let live_hira = self.preview_hiragana(&lower, self.resolve_trailing_n_in_preview);
                let live_hk = jpen_segmenter::to_halfwidth_katakana(&live_hira);
                self.display_preedit.clone_from(&live_hk);
                self.candidates.clear();
                push_unique(&mut self.candidates, live_hk);
                self.sync_composing_annotations(&live_hira);
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::Auto | PreeditOverride::ForceJapanese => {}
        }

        let seg = self.segment_current_preedit();
        self.ends_with_english = seg.ends_with_english;
        self.is_all_english = seg.is_all_english;

        // Pure English / URL / CLI flag span: zero-latency exact ASCII preview.
        if seg.is_all_english {
            self.display_preedit.clone_from(&self.raw_preedit);
            self.candidates.clear();
            push_unique(&mut self.candidates, self.raw_preedit.clone());
            self.sync_composing_annotations(&self.raw_preedit.clone());
            self.selected_idx = 0;
            return;
        }

        // Classic mode, Esc Hiragana-lock, no reading-guarded dictionary, or `< 2` Japanese morae
        // (`あ`, `きょ`, `えー`, `ん？`): display clean Hiragana + preserved English without Kanji flash!
        if !self.config.live_conversion
            || self.hiragana_locked
            || self.dict.is_none()
            || seg.japanese_mora_count < 2
        {
            self.display_preedit.clone_from(&seg.mixed_yomi_live);
            self.populate_predictions(&seg);
            return;
        }

        // Fast `O(1)` consonant-keystroke reuse: while the user is mid-syllable (`pending_romaji_tail`
        // like `"k"`, `"sh"`, `"t"`, `"n"`), reuse `last_stable_surface` and append the pending tail!
        if !seg.stable_convert_prefix.is_empty()
            && seg.stable_convert_prefix == self.last_stable_prefix
            && !self.last_stable_surface.is_empty()
        {
            self.display_preedit =
                format!("{}{}", self.last_stable_surface, seg.pending_romaji_tail);
            self.populate_predictions(&seg);
            return;
        }

        // Evaluate reading-guarded Live Kanji Conversion on `seg.stable_convert_prefix`
        let live_surface = self.compute_live_surface_for_prefix(&seg);
        self.last_stable_prefix = seg.stable_convert_prefix.clone();
        self.last_stable_surface.clone_from(&live_surface);
        self.display_preedit = format!("{live_surface}{}", seg.pending_romaji_tail);
        self.populate_predictions(&seg);
    }

    fn compute_live_surface_for_prefix(&mut self, seg: &SegmentedInput) -> String {
        let stable_yomi = &seg.stable_convert_prefix;
        if stable_yomi.is_empty() {
            return String::new();
        }

        // 0. Explicit User Feedback Lexicon exact match takes highest priority!
        if seg.pending_romaji_tail.is_empty()
            && let Some(taught) = self
                .user_lexicon
                .lookup_by_raw(&self.raw_preedit)
                .into_iter()
                .next()
        {
            return taught;
        }
        if let Some(taught) = self
            .user_lexicon
            .lookup_by_reading(stable_yomi)
            .into_iter()
            .next()
        {
            return taught;
        }

        // 1. User ZBT episodic exact match takes top priority (protects user vocabulary from neural override!)
        if seg.pending_romaji_tail.is_empty()
            && let Some((ep_text, _)) = self
                .engine
                .lookup_episodic(self.raw_preedit.as_bytes())
                .into_iter()
                .next()
            && !self
                .user_lexicon
                .is_suppressed(stable_yomi, &ep_text)
        {
            return ep_text;
        }
        if let Some((ep_text, _)) = self
            .engine
            .lookup_episodic(stable_yomi.as_bytes())
            .into_iter()
            .next()
            && !self
                .user_lexicon
                .is_suppressed(stable_yomi, &ep_text)
        {
            return ep_text;
        }

        // 2. Exact-reading OR Consonant-Subsequence Shorthand Mozc Lattice + cached Galois-03a reranking
        let Some(dict) = self.dict.clone() else {
            return stable_yomi.clone();
        };
        let expanded_spans = self.user_lexicon.expanded_spans();
        let suppressed_owned: Vec<(String, String)> = self
            .user_lexicon
            .suppressed_pairs()
            .into_iter()
            .map(|(r, s)| (r.to_string(), s.to_string()))
            .collect();
        let suppressed_refs: Vec<(&str, &str)> = suppressed_owned
            .iter()
            .map(|(r, s)| (r.as_str(), s.as_str()))
            .collect();

        let has_english_span = seg
            .spans
            .iter()
            .any(|s| matches!(s, JpEnSpan::English { .. }));
        if seg.has_shorthand && !has_english_span {
            let sh_paths = dict.convert_shorthand_nbest_with_user(
                &self.raw_preedit,
                MAX_NEURAL_RERANK_PATHS,
                &expanded_spans,
                &suppressed_refs,
            );
            if !sh_paths.is_empty() {
                let top_reading: String = sh_paths[0]
                    .segments
                    .iter()
                    .map(|s| s.reading.as_str())
                    .collect();
                let raw = self.raw_preedit.clone();
                if let Some(best) = self
                    .rerank_lattice_with_galois(&dict, &raw, &top_reading, &sh_paths, true)
                    .into_iter()
                    .next()
                {
                    return best;
                }
            }
        }

        let yomi_chars = stable_yomi.chars().count();
        let nbest_count = if yomi_chars <= 11 {
            MAX_NEURAL_RERANK_PATHS
        } else {
            3
        };
        let lattice_paths = dict.convert_nbest_extended(
            stable_yomi,
            nbest_count,
            &expanded_spans,
            &suppressed_refs,
        );
        if lattice_paths.is_empty() {
            return stable_yomi.clone();
        }
        let rom_for_prefix = if seg.pending_romaji_tail.is_empty() {
            self.raw_preedit.clone()
        } else {
            let cut = self
                .raw_preedit
                .len()
                .saturating_sub(seg.pending_romaji_tail.len());
            self.raw_preedit[..cut].to_string()
        };
        self.rerank_lattice_with_galois(&dict, &rom_for_prefix, stable_yomi, &lattice_paths, true)
            .into_iter()
            .next()
            .unwrap_or_else(|| stable_yomi.clone())
    }

    fn populate_selecting_candidates(&mut self) {
        if self.raw_preedit.is_empty() {
            self.bunsetsu.clear();
            self.focused_bunsetsu = 0;
            self.candidates.clear();
            self.candidate_annotations.clear();
            self.display_preedit.clear();
            self.selected_idx = 0;
            return;
        }

        let raw = self.raw_preedit.clone();
        let seg = self.segment_raw(&raw);
        let yomi = seg.mixed_yomi_convert.clone();
        let has_special = self.config.special_convert_enabled
            && !special_convert::special_candidates(&raw, &yomi, self.tz_offset_secs).is_empty();
        let has_english_span = seg
            .spans
            .iter()
            .any(|s| matches!(s, JpEnSpan::English { .. }));
        let ascii_override = matches!(
            self.preedit_override,
            PreeditOverride::ForceAscii(_) | PreeditOverride::ForceFullAscii(_)
        );

        let can_split_bunsetsu = !has_special
            && !seg.is_all_english
            && !has_english_span
            && !seg.has_shorthand
            && !ascii_override
            && z_symbol_variants(&raw).is_none()
            && !yomi.chars().any(|c| c.is_ascii_alphabetic())
            && yomi.chars().count() >= 2;

        if can_split_bunsetsu && let Some(dict) = self.dict.clone() {
            let expanded_spans = self.user_lexicon.expanded_spans();
            let parts = dict.segment_reading_into_bunsetsu(&yomi, &expanded_spans);
            if parts.len() >= 2 {
                let mut clauses = Vec::with_capacity(parts.len());
                for part in parts {
                    let part_raw = romaji_fallback::hiragana_to_canonical_romaji(&part);
                    let mut clause = self.build_clause_for_reading(&part, &part_raw, false);
                    if self.forced_input_mode == ForcedInputMode::Auto {
                        let forced_top = match self.preedit_override {
                            PreeditOverride::ForceHiragana => Some(part.clone()),
                            PreeditOverride::ForceKatakana => {
                                Some(jpen_segmenter::to_fullwidth_katakana(&part))
                            }
                            PreeditOverride::ForceHalfKatakana => {
                                Some(jpen_segmenter::to_halfwidth_katakana(&part))
                            }
                            _ => None,
                        };
                        if let Some(ft) = forced_top
                            && !ft.is_empty()
                        {
                            promote_candidate(&mut clause, &part, ft, self);
                        }
                    }
                    clauses.push(clause);
                }
                self.bunsetsu = clauses;
                self.focused_bunsetsu = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
                self.sync_from_bunsetsu();
                return;
            }
        }

        // Single-bunsetsu fallback (special convert, English, shorthand, single word, or no dict)
        let mut clause = self.build_full_single_clause(&raw, &yomi);
        if self.forced_input_mode == ForcedInputMode::Auto {
            let forced_top = match self.preedit_override {
                PreeditOverride::ForceHiragana => {
                    Some(self.romaji_to_hira_configured(&raw.to_ascii_lowercase(), true))
                }
                PreeditOverride::ForceKatakana => {
                    let h = self.romaji_to_hira_configured(&raw.to_ascii_lowercase(), true);
                    Some(jpen_segmenter::to_fullwidth_katakana(&h))
                }
                PreeditOverride::ForceHalfKatakana => {
                    let h = self.romaji_to_hira_configured(&raw.to_ascii_lowercase(), true);
                    Some(jpen_segmenter::to_halfwidth_katakana(&h))
                }
                PreeditOverride::ForceFullAscii(cycle) => {
                    Some(jpen_segmenter::to_fullwidth_ascii(&cycle.apply(&raw)))
                }
                PreeditOverride::ForceAscii(cycle) => Some(cycle.apply(&raw)),
                PreeditOverride::Auto | PreeditOverride::ForceJapanese => None,
            };
            if let Some(ft) = forced_top
                && !ft.is_empty()
            {
                let r = clause.reading.clone();
                promote_candidate(&mut clause, &r, ft, self);
            }
        }
        let max_sel = clause.candidates.len().saturating_sub(1);
        clause.selected_idx = self.selected_idx.min(max_sel);
        self.bunsetsu = vec![clause];
        self.focused_bunsetsu = 0;
        self.sync_from_bunsetsu();
    }

    fn refresh_selecting_annotations(&mut self) {
        let mut updated_clauses = Vec::with_capacity(self.bunsetsu.len());
        for c in self.bunsetsu.clone() {
            let special = if self.config.special_convert_enabled {
                special_convert::special_candidates(&c.raw_slice, &c.reading, self.tz_offset_secs)
            } else {
                Vec::new()
            };
            let anns: Vec<String> = c
                .candidates
                .iter()
                .map(|surf| self.annotate_single_candidate(&c.reading, surf, &special, None))
                .collect();
            updated_clauses.push(BunsetsuClause {
                annotations: anns,
                ..c
            });
        }
        self.bunsetsu = updated_clauses;
        self.sync_from_bunsetsu();
    }

    fn build_full_single_clause(&mut self, raw: &str, yomi: &str) -> BunsetsuClause {
        let special = if self.config.special_convert_enabled {
            special_convert::special_candidates(raw, yomi, self.tz_offset_secs)
        } else {
            Vec::new()
        };
        let top_k = self.opts.top_k.max(MAX_NEURAL_RERANK_PATHS);
        let cands = self.compute_ranked_candidates_internal(raw, top_k, false, &special);
        let reading = if !yomi.is_empty() {
            yomi.to_string()
        } else {
            raw.to_string()
        };
        let annotations: Vec<String> = cands
            .iter()
            .map(|surf| self.annotate_single_candidate(&reading, surf, &special, None))
            .collect();
        BunsetsuClause {
            reading,
            raw_slice: raw.to_string(),
            candidates: cands,
            annotations,
            selected_idx: 0,
        }
    }

    fn build_clause_for_reading(
        &mut self,
        reading: &str,
        raw_slice: &str,
        include_special: bool,
    ) -> BunsetsuClause {
        let special = if include_special && self.config.special_convert_enabled {
            special_convert::special_candidates(raw_slice, reading, self.tz_offset_secs)
        } else {
            Vec::new()
        };
        let mut deduped: Vec<String> = Vec::with_capacity(MAX_EXACT_READING_CANDIDATES + 12);

        // 0. UserLexicon exact match
        for taught in self.user_lexicon.lookup_by_reading(reading) {
            push_unique(&mut deduped, taught);
        }
        if !raw_slice.is_empty() && raw_slice != reading {
            for taught in self.user_lexicon.lookup_by_raw(raw_slice) {
                push_unique(&mut deduped, taught);
            }
        }

        // 1. Explicit-syntax dynamic special candidates (`=1+2`, `U+3042`, `100-0001`, `えもじ`, `きごう`, ...) rank #1;
        //    everyday words with date/emoji suggestions (`きょう`, `わら`, `てんき`) keep the normal top-1 Kanji first
        //    and insert special suggestions immediately at #2+ just like Google Japanese Input / MS-IME.
        let explicit_special = is_explicit_special_syntax(raw_slice, reading, &special);
        if explicit_special {
            for sp in &special {
                push_unique(&mut deduped, sp.surface.clone());
            }
        }

        // 2. ZBT episodic exact match (excluding suppressed)
        for (ep_text, _hits) in self.engine.lookup_episodic(reading.as_bytes()) {
            if !self.user_lexicon.is_suppressed(reading, &ep_text) {
                push_unique(&mut deduped, ep_text);
            }
        }
        if !raw_slice.is_empty() && raw_slice != reading {
            for (ep_text, _hits) in self.engine.lookup_episodic(raw_slice.as_bytes()) {
                if !self.user_lexicon.is_suppressed(reading, &ep_text) {
                    push_unique(&mut deduped, ep_text);
                }
            }
        }

        // 3. UserHistory exact match (excluding suppressed)
        for h_surf in self.user_history.lookup_exact(reading, 4) {
            if !self.user_lexicon.is_suppressed(reading, &h_surf) {
                push_unique(&mut deduped, h_surf);
            }
        }

        // 4. Lattice + Galois-03a neural reranking (top 8 paths only for low latency)
        if let Some(dict) = self.dict.clone() {
            let expanded_spans = self.user_lexicon.expanded_spans();
            let suppressed_owned: Vec<(String, String)> = self
                .user_lexicon
                .suppressed_pairs()
                .into_iter()
                .map(|(r, s)| (r.to_string(), s.to_string()))
                .collect();
            let suppressed_refs: Vec<(&str, &str)> = suppressed_owned
                .iter()
                .map(|(r, s)| (r.as_str(), s.as_str()))
                .collect();

            let lattice_paths = dict.convert_nbest_extended(
                reading,
                MAX_NEURAL_RERANK_PATHS,
                &expanded_spans,
                &suppressed_refs,
            );
            if !lattice_paths.is_empty() {
                let reranked = self.rerank_lattice_with_galois(
                    &dict,
                    raw_slice,
                    reading,
                    &lattice_paths,
                    false,
                );
                for text in reranked {
                    if !self.user_lexicon.is_suppressed(reading, &text) {
                        push_unique(&mut deduped, text);
                    }
                }
            }

            // 5. Full single-kanji & homophone expansion (up to 128 entries in cost order, suppressed excluded)
            for exact_surf in
                dict.exact_reading_candidates(reading, MAX_EXACT_READING_CANDIDATES)
            {
                if !self.user_lexicon.is_suppressed(reading, &exact_surf) {
                    push_unique(&mut deduped, exact_surf);
                }
            }
        }

        // 6. Full-width ASCII symbol variants when present
        for sym_var in romaji_fallback::fullwidth_symbol_variants(raw_slice) {
            push_unique(&mut deduped, sym_var);
        }

        // 7. Deterministic Hiragana & Katakana fallbacks
        push_unique(&mut deduped, reading.to_string());
        push_unique(&mut deduped, romaji_fallback::hiragana_to_katakana(reading));

        if !special.is_empty() && !explicit_special {
            insert_special_after_top1(&mut deduped, &special);
        }

        let annotations: Vec<String> = deduped
            .iter()
            .map(|surf| self.annotate_single_candidate(reading, surf, &special, None))
            .collect();
        BunsetsuClause {
            reading: reading.to_string(),
            raw_slice: raw_slice.to_string(),
            candidates: deduped,
            annotations,
            selected_idx: 0,
        }
    }

    /// Priority order for candidate annotations:
    /// 1. `special_convert` annotation
    /// 2. `UserLexicon` comment or POS label
    /// 3. Optional caller-provided fallback note (e.g. `[履歴]`, `[学習]`, `[定型句]`)
    /// 4. `annotations::annotate_candidate(reading, surface)`
    fn annotate_single_candidate(
        &self,
        reading: &str,
        surface: &str,
        special: &[SpecialCandidate],
        extra_note: Option<&str>,
    ) -> String {
        if !self.config.show_annotations || surface.is_empty() {
            return String::new();
        }
        if let Some(sp) = special
            .iter()
            .find(|c| c.surface == surface && !c.annotation.is_empty())
        {
            return sp.annotation.clone();
        }
        if let Some(entry) = self.user_lexicon.entries().iter().find(|e| {
            !e.pos.is_suppression()
                && e.surface == surface
                && ((!reading.is_empty() && e.reading_hira == reading)
                    || (!reading.is_empty() && e.raw_key == reading)
                    || e.reading_hira.is_empty())
        }) {
            if !entry.comment.is_empty() {
                return entry.comment.clone();
            }
            return entry.pos.as_label().to_string();
        }
        if let Some(n) = extra_note
            && !n.is_empty()
        {
            return n.to_string();
        }
        annotations::annotate_candidate(reading, surface)
    }

    fn commit_to_engine(&mut self, raw_keys: &str, chosen: &str) {
        let hira = self.reading_for_history(raw_keys);
        self.commit_to_engine_with_reading(raw_keys, &hira, chosen);
    }

    fn commit_to_engine_with_reading(&mut self, raw_keys: &str, reading_hira: &str, chosen: &str) {
        self.invalidate_caches();
        let learn = !self.is_incognito();
        // Keep ZBT updates inside Galois-03a's in-distribution clause window (`<= 64` bytes).
        if raw_keys.len() <= 64 && chosen.len() <= 128 {
            self.engine
                .commit_clause_with_options(raw_keys.as_bytes(), chosen, learn);
        }
        if learn {
            self.user_history.record(raw_keys, reading_hira, chosen);
        }
    }

    fn commit_candidate_at(&mut self, idx: usize) -> ImeOutcome {
        if let Some(chosen) = self.candidates.get(idx).cloned() {
            let raw = self.raw_preedit.clone();
            let bunsetsu = self.bunsetsu.clone();
            if let Some(clause) = self.bunsetsu.get(self.focused_bunsetsu) {
                let r = clause.reading.clone();
                self.commit_to_engine_with_reading(&raw, &r, &chosen);
            } else {
                self.commit_to_engine(&raw, &chosen);
            }
            self.last_commit = Some(LastCommitRecord {
                raw_preedit: raw,
                committed_text: chosen.clone(),
                bunsetsu,
                focused_bunsetsu: self.focused_bunsetsu,
            });
            self.clear_preedit_state();
            ImeOutcome::Committed {
                text: chosen,
                view: self.view(),
            }
        } else {
            ImeOutcome::Updated(self.view())
        }
    }

    fn commit_current_selection(&mut self) -> String {
        let raw = self.raw_preedit.clone();
        let bunsetsu = self.bunsetsu.clone();
        let focused = self.focused_bunsetsu;

        let chosen = if !self.bunsetsu.is_empty() {
            let full: String = self
                .bunsetsu
                .iter()
                .map(BunsetsuClause::selected_surface)
                .collect();
            if self.bunsetsu.len() == 1 {
                let r = self.bunsetsu[0].reading.clone();
                self.commit_to_engine_with_reading(&raw, &r, &full);
            } else {
                for c in &bunsetsu {
                    let key = if !c.raw_slice.is_empty() {
                        c.raw_slice.as_str()
                    } else {
                        c.reading.as_str()
                    };
                    self.commit_to_engine_with_reading(key, &c.reading, c.selected_surface());
                }
            }
            full
        } else {
            let text = self
                .candidates
                .get(self.selected_idx)
                .cloned()
                .unwrap_or_else(|| self.resolve_composing_commit_text());
            self.commit_to_engine(&raw, &text);
            text
        };

        self.last_commit = Some(LastCommitRecord {
            raw_preedit: raw,
            committed_text: chosen.clone(),
            bunsetsu,
            focused_bunsetsu: focused,
        });
        self.clear_preedit_state();
        chosen
    }

    fn clear_preedit_state(&mut self) {
        self.phase = ImePhase::Idle;
        self.raw_preedit.clear();
        self.cursor_char_idx = 0;
        self.display_preedit.clear();
        self.bunsetsu.clear();
        self.focused_bunsetsu = 0;
        self.candidates.clear();
        self.candidate_annotations.clear();
        self.selected_idx = 0;
        self.is_prediction = false;
        self.hiragana_locked = false;
        self.resolve_trailing_n_in_preview = false;
        self.preedit_override = PreeditOverride::Auto;
        self.ends_with_english = false;
        self.is_all_english = false;
        self.last_stable_prefix.clear();
        self.last_stable_surface.clear();
        self.last_live_segments.clear();
    }

    fn sync_from_bunsetsu(&mut self) {
        if self.bunsetsu.is_empty() {
            self.display_preedit.clear();
            self.candidates.clear();
            self.candidate_annotations.clear();
            self.selected_idx = 0;
            return;
        }
        self.focused_bunsetsu = self.focused_bunsetsu.min(self.bunsetsu.len() - 1);
        self.display_preedit = self
            .bunsetsu
            .iter()
            .map(BunsetsuClause::selected_surface)
            .collect();
        let focused = &self.bunsetsu[self.focused_bunsetsu];
        self.candidates = focused.candidates.clone();
        self.candidate_annotations = focused.annotations.clone();
        if self.candidate_annotations.len() != self.candidates.len() {
            self.candidate_annotations
                .resize(self.candidates.len(), String::new());
        }
        self.selected_idx = if self.candidates.is_empty() {
            0
        } else {
            focused.selected_idx.min(self.candidates.len() - 1)
        };
    }

    fn sync_display_preedit(&mut self) {
        self.display_preedit = self
            .candidates
            .get(self.selected_idx)
            .cloned()
            .unwrap_or_else(|| self.raw_preedit.clone());
    }

    fn compute_ranked_candidates(
        &mut self,
        raw_preedit: &str,
        top_k: usize,
        apply_hysteresis: bool,
    ) -> Vec<String> {
        let seg = self.segment_raw(raw_preedit);
        let special = if self.config.special_convert_enabled {
            special_convert::special_candidates(
                raw_preedit,
                &seg.mixed_yomi_convert,
                self.tz_offset_secs,
            )
        } else {
            Vec::new()
        };
        self.compute_ranked_candidates_internal(raw_preedit, top_k, apply_hysteresis, &special)
    }

    fn compute_ranked_candidates_internal(
        &mut self,
        raw_preedit: &str,
        top_k: usize,
        apply_hysteresis: bool,
        special: &[SpecialCandidate],
    ) -> Vec<String> {
        let seg = self.segment_raw(raw_preedit);
        let yomi = seg.mixed_yomi_convert;
        let full_pure_hira = self.romaji_to_hira_configured(raw_preedit, true);
        let kata = romaji_fallback::hiragana_to_katakana(&full_pure_hira);

        let mut deduped: Vec<String> = Vec::with_capacity(top_k + MAX_EXACT_READING_CANDIDATES + 5);

        // 0. Explicit User Feedback Lexicon exact matches always rank #1!
        for taught in self.user_lexicon.lookup_by_raw(raw_preedit) {
            push_unique(&mut deduped, taught);
        }
        if yomi != raw_preedit {
            for taught in self.user_lexicon.lookup_by_reading(&yomi) {
                push_unique(&mut deduped, taught);
            }
        }
        if full_pure_hira != yomi && full_pure_hira != raw_preedit {
            for taught in self.user_lexicon.lookup_by_reading(&full_pure_hira) {
                push_unique(&mut deduped, taught);
            }
        }

        // 0.5. Explicit-syntax dynamic special conversions (`=1+2`, `U+3042`, `100-0001`, `えもじ`, ...) rank #1;
        //      everyday words (`きょう`, `あした`, `わら`, `てんき`) keep top-1 Kanji first and place dates/emojis at #2+.
        let explicit_special = is_explicit_special_syntax(raw_preedit, &yomi, special);
        if explicit_special {
            for sp in special {
                push_unique(&mut deduped, sp.surface.clone());
            }
        }

        // 1. User ZBT Episodic Fast Memory exact matches always take top priority!
        for (ep_text, _hits) in self.engine.lookup_episodic(raw_preedit.as_bytes()) {
            if !self.user_lexicon.is_suppressed(&yomi, &ep_text) {
                push_unique(&mut deduped, ep_text);
            }
        }
        if yomi != raw_preedit {
            for (ep_text, _hits) in self.engine.lookup_episodic(yomi.as_bytes()) {
                if !self.user_lexicon.is_suppressed(&yomi, &ep_text) {
                    push_unique(&mut deduped, ep_text);
                }
            }
        }

        // 1.2. UserHistory exact matches (frequency + recency weighted)
        for h_surf in self.user_history.lookup_exact(&yomi, 4) {
            if !self.user_lexicon.is_suppressed(&yomi, &h_surf) {
                push_unique(&mut deduped, h_surf);
            }
        }

        // 1.5. SKK / Google Japanese Input `z`-prefix arrow & symbol shortcuts (`zl` -> `→`, `⇒`, `➔`, `⟶`, `->`):
        //      Immediately rank the primary symbol #1 and populate rich directional/typographic variants!
        if let Some(variants) = z_symbol_variants(raw_preedit) {
            for &sym in variants {
                push_unique(&mut deduped, sym.to_string());
            }
            push_unique(&mut deduped, raw_preedit.to_string());
            return deduped;
        }

        // 2. Pure English / URL / CLI flag / spaced English sentence:
        //    Rank exact typed ASCII #1, Titlecase/UPPER variants if single word, plus Hiragana/Katakana
        //    transliterations when forced via `Shift+Space` / `Tab`!
        if seg.is_all_english && special.is_empty() {
            push_unique(&mut deduped, raw_preedit.to_string());
            if !raw_preedit.contains(' ') && raw_preedit.chars().all(|c| c.is_ascii_alphabetic()) {
                if let Some(canonical) = canonical_brand_casing(raw_preedit) {
                    push_unique(&mut deduped, canonical.to_string());
                } else {
                    let mut chars = raw_preedit.chars();
                    if let Some(first) = chars.next() {
                        let title = format!(
                            "{}{}",
                            first.to_ascii_uppercase(),
                            chars.as_str().to_ascii_lowercase()
                        );
                        push_unique(&mut deduped, title);
                    }
                }
            }
            for sym_var in romaji_fallback::fullwidth_symbol_variants(raw_preedit) {
                push_unique(&mut deduped, sym_var);
            }
            if !full_pure_hira.chars().any(|c| c.is_ascii_alphabetic()) {
                push_unique(&mut deduped, full_pure_hira);
                push_unique(&mut deduped, kata);
            }
            return deduped;
        }

        // 3. Shorthand / vowel-omission conversion (`anmrsgkhni` -> `あんまりすごくはない`,
        //    `nhng` -> `日本語`, `rgt` -> `ありがとう`, `knnchwa` -> `こんにちは`, `tkyo` -> `東京`)
        let has_english_span = seg
            .spans
            .iter()
            .any(|s| matches!(s, JpEnSpan::English { .. }));
        let shorthand_mode = !has_english_span
            && !seg.is_all_english
            && (seg.has_shorthand
                || romaji_fallback::is_pure_consonant_skeleton(raw_preedit)
                || romaji_fallback::has_unparsed_lowercase_consonants(raw_preedit, &yomi));

        if shorthand_mode && special.is_empty() {
            let dict_clone = self.dict.clone();
            if let Some(ref dict) = dict_clone {
                let expanded_spans = self.user_lexicon.expanded_spans();
                let suppressed_owned: Vec<(String, String)> = self
                    .user_lexicon
                    .suppressed_pairs()
                    .into_iter()
                    .map(|(r, s)| (r.to_string(), s.to_string()))
                    .collect();
                let suppressed_refs: Vec<(&str, &str)> = suppressed_owned
                    .iter()
                    .map(|(r, s)| (r.as_str(), s.as_str()))
                    .collect();

                let sh_nbest = (top_k * 2).clamp(MAX_NEURAL_RERANK_PATHS, 10);
                let sh_paths = dict.convert_shorthand_nbest_with_user(
                    raw_preedit,
                    sh_nbest,
                    &expanded_spans,
                    &suppressed_refs,
                );
                if !sh_paths.is_empty() {
                    let top_reading: String = sh_paths[0]
                        .segments
                        .iter()
                        .map(|s| s.reading.as_str())
                        .collect();
                    let reranked = self.rerank_lattice_with_galois(
                        dict,
                        raw_preedit,
                        &top_reading,
                        &sh_paths,
                        apply_hysteresis,
                    );
                    for text in reranked {
                        if !self.user_lexicon.is_suppressed(&top_reading, &text) {
                            push_unique(&mut deduped, text);
                        }
                    }
                    // Also include pure Hiragana reading of the top shorthand path!
                    if !top_reading.is_empty() {
                        push_unique(&mut deduped, top_reading);
                    }
                }
            }

            if deduped.len() < 2 {
                let rescue_opts = ConvertOptions {
                    top_k: top_k.max(4),
                    max_output_bytes: (raw_preedit.len() * 6 + 12).min(72),
                    ..self.opts.clone()
                };
                let neural = self
                    .engine
                    .convert_preedit(raw_preedit.as_bytes(), &rescue_opts);
                for cand in neural {
                    if cand.text.is_empty() {
                        continue;
                    }
                    let avg_lp = cand.score / (cand.text.len().max(1) as f32);
                    let floor = if dict_clone.is_some() {
                        SHORTHAND_CONFIDENCE_FLOOR_PER_BYTE
                    } else {
                        FALLBACK_CONFIDENCE_FLOOR_PER_BYTE
                    };
                    if avg_lp < floor {
                        continue;
                    }
                    if let Some(ref d) = dict_clone
                        && !cand.text.chars().all(|ch| d.is_valid_daily_char(ch))
                    {
                        continue;
                    }
                    push_unique(&mut deduped, cand.text);
                }
            }
            if !yomi.chars().any(|c| c.is_ascii_alphabetic()) {
                push_unique(&mut deduped, yomi);
                push_unique(&mut deduped, kata);
            }
            push_unique(&mut deduped, raw_preedit.to_string());
            return deduped;
        }

        // 4. Exact-Reading Mozc OSS Viterbi Lattice + Galois-03a O(1) Neural Context Reranker!
        if let Some(dict) = self.dict.clone() {
            let expanded_spans = self.user_lexicon.expanded_spans();
            let suppressed_owned: Vec<(String, String)> = self
                .user_lexicon
                .suppressed_pairs()
                .into_iter()
                .map(|(r, s)| (r.to_string(), s.to_string()))
                .collect();
            let suppressed_refs: Vec<(&str, &str)> = suppressed_owned
                .iter()
                .map(|(r, s)| (r.as_str(), s.as_str()))
                .collect();

            let yomi_chars = yomi.chars().count();
            let nbest_count = if yomi_chars <= 11 && raw_preedit.len() <= 26 {
                (top_k * 2).clamp(MAX_NEURAL_RERANK_PATHS, 10)
            } else {
                3
            };
            let lattice_paths =
                dict.convert_nbest_extended(&yomi, nbest_count, &expanded_spans, &suppressed_refs);
            if !lattice_paths.is_empty() {
                let reranked = self.rerank_lattice_with_galois(
                    &dict,
                    raw_preedit,
                    &yomi,
                    &lattice_paths,
                    apply_hysteresis,
                );
                for text in reranked {
                    if !self.user_lexicon.is_suppressed(&yomi, &text) {
                        push_unique(&mut deduped, text);
                    }
                }
            }

            // Expand up to 128 exact-reading single-kanji & homophone variants (suppressed excluded)
            if !yomi.chars().any(|c| c.is_ascii_alphabetic()) {
                for exact_surf in dict.exact_reading_candidates(&yomi, MAX_EXACT_READING_CANDIDATES)
                {
                    if !self.user_lexicon.is_suppressed(&yomi, &exact_surf) {
                        push_unique(&mut deduped, exact_surf);
                    }
                }
            }
        } else {
            // Fallback when running without `.hcdict` (e.g. standalone micro tests)
            let active_opts = ConvertOptions {
                top_k: top_k.max(4),
                ..self.opts.clone()
            };
            let neural = self
                .engine
                .convert_preedit(raw_preedit.as_bytes(), &active_opts);
            for cand in neural {
                if !cand.text.is_empty() {
                    let avg_lp = cand.score / (cand.text.len().max(1) as f32);
                    if avg_lp >= FALLBACK_CONFIDENCE_FLOOR_PER_BYTE {
                        push_unique(&mut deduped, cand.text);
                    }
                }
            }
        }

        // 4.5. Extended full-width symbol variants (when present)
        for sym_var in romaji_fallback::fullwidth_symbol_variants(raw_preedit) {
            push_unique(&mut deduped, sym_var);
        }

        // 5. Deterministic Hiragana (mixed & pure), Katakana, and Raw ASCII fallbacks
        push_unique(&mut deduped, yomi);
        if full_pure_hira != raw_preedit {
            push_unique(&mut deduped, full_pure_hira);
        }
        push_unique(&mut deduped, kata);
        push_unique(&mut deduped, raw_preedit.to_string());
        if !special.is_empty() && !explicit_special && !apply_hysteresis {
            insert_special_after_top1(&mut deduped, special);
        }
        deduped
    }

    fn score_candidates_cached(&mut self, rom_key: &str, targets: &[String]) -> Vec<f32> {
        if let Some((_, cached_pairs)) = self.chunk_score_cache.iter().find(|(k, _)| k == rom_key)
            && cached_pairs.len() == targets.len()
            && cached_pairs
                .iter()
                .zip(targets.iter())
                .all(|((cs, _), t)| cs == t)
        {
            return cached_pairs.iter().map(|(_, s)| *s).collect();
        }

        let scores = self
            .engine
            .score_candidates_shared_prefix(rom_key.as_bytes(), targets);
        if self.chunk_score_cache.len() >= MAX_CHUNK_SCORE_CACHE_ENTRIES {
            self.chunk_score_cache.remove(0);
        }
        let pairs: Vec<(String, f32)> = targets
            .iter()
            .cloned()
            .zip(scores.iter().copied())
            .collect();
        self.chunk_score_cache.push((rom_key.to_string(), pairs));
        scores
    }

    /// Reranks exact-reading Mozc lattice N-best paths using `Galois-03a` neural log-likelihood,
    /// per-chunk LRU score caching (`< 3 ms` incremental live updates on long sentences), and
    /// prefix hysteresis (`+0.35` nats stability bonus on non-final chunks during Live Conversion).
    fn rerank_lattice_with_galois(
        &mut self,
        dict: &MozcLatticeDict,
        raw_preedit: &str,
        yomi: &str,
        paths: &[LatticePath],
        apply_hysteresis: bool,
    ) -> Vec<String> {
        if paths.is_empty() {
            return Vec::new();
        }

        let yomi_chars = yomi.chars().count();
        let has_clause_symbol = yomi.chars().any(|c| {
            matches!(
                c,
                '←' | '↓' | '↑' | '→' | '『' | '』' | '‥' | '…' | '・' | '〜'
            )
        });
        if !has_clause_symbol && yomi_chars <= 11 && raw_preedit.len() <= 26 {
            if paths.len() == 1 {
                if apply_hysteresis {
                    self.last_live_segments = vec![(yomi.to_string(), paths[0].surface.clone())];
                }
                return vec![paths[0].surface.clone()];
            }
            let eval_count = paths.len().min(MAX_NEURAL_RERANK_PATHS);
            let targets: Vec<String> = paths[..eval_count]
                .iter()
                .map(|p| p.surface.clone())
                .collect();
            let raw_scores = self.score_candidates_cached(raw_preedit, &targets);
            let adj_scores: Vec<f32> = raw_scores
                .into_iter()
                .zip(targets.iter())
                .map(|(lp, surf)| {
                    lp + (count_cjk_kanji(surf) as f32) * KANJI_BYTE_ENTROPY_COMPENSATION_NATS
                })
                .collect();
            let max_adj = adj_scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);

            let mut scored_indices: Vec<(usize, f32)> = Vec::with_capacity(paths.len());
            for (idx, path) in paths.iter().enumerate() {
                let mozc_nats = -(path.total_cost as f32) / MOZC_COST_PER_NAT;
                let neural_bonus = if idx < adj_scores.len() && max_adj.is_finite() {
                    (adj_scores[idx] - max_adj).clamp(-6.0, 0.0) * NEURAL_RERANK_WEIGHT
                } else {
                    -6.0 * NEURAL_RERANK_WEIGHT
                };
                scored_indices.push((idx, mozc_nats + neural_bonus));
            }
            scored_indices
                .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            let ordered: Vec<String> = scored_indices
                .into_iter()
                .map(|(idx, _)| paths[idx].surface.clone())
                .collect();
            if apply_hysteresis && let Some(top) = ordered.first() {
                self.last_live_segments = vec![(yomi.to_string(), top.clone())];
            }
            return ordered;
        }

        // Factorized per-chunk reranking for long multi-clause inputs (`O(M)` chunks, cached!)
        let base_chunks = group_segments_into_chunks(&paths[0].segments, MAX_CHUNK_READING_CHARS);
        let num_chunks = base_chunks.len();
        let prev_segments = self.last_live_segments.clone();
        let mut new_live_segments: Vec<(String, String)> = Vec::with_capacity(num_chunks);
        let mut winning_chunks: Vec<String> = Vec::with_capacity(num_chunks);
        let mut runner_ups: Vec<(usize, String, f32)> = Vec::new();

        for (c_idx, (c_yomi, c_default_surf)) in base_chunks.iter().enumerate() {
            let is_single_sym = c_yomi == c_default_surf
                && c_yomi.chars().count() == 1
                && matches!(
                    c_yomi.chars().next(),
                    Some(
                        '←' | '↓'
                            | '↑'
                            | '→'
                            | '⇒'
                            | '⇐'
                            | '『'
                            | '』'
                            | '‥'
                            | '…'
                            | '・'
                            | '〜'
                    )
                );
            if c_yomi.is_ascii() || is_single_sym {
                new_live_segments.push((c_yomi.clone(), c_default_surf.clone()));
                winning_chunks.push(c_default_surf.clone());
                continue;
            }

            let expanded_spans = self.user_lexicon.expanded_spans();
            let suppressed_owned: Vec<(String, String)> = self
                .user_lexicon
                .suppressed_pairs()
                .into_iter()
                .map(|(r, s)| (r.to_string(), s.to_string()))
                .collect();
            let suppressed_refs: Vec<(&str, &str)> = suppressed_owned
                .iter()
                .map(|(r, s)| (r.as_str(), s.as_str()))
                .collect();
            let local_paths =
                dict.convert_nbest_extended(c_yomi, 4, &expanded_spans, &suppressed_refs);
            let best_cost = local_paths.first().map_or(0, |p| p.total_cost);
            let contenders: Vec<&LatticePath> = local_paths
                .iter()
                .filter(|p| p.total_cost - best_cost <= CHUNK_AMBIGUITY_COST_WINDOW)
                .take(4)
                .collect();

            if contenders.len() <= 1 {
                let chosen = contenders
                    .first()
                    .map_or_else(|| c_default_surf.clone(), |p| p.surface.clone());
                new_live_segments.push((c_yomi.clone(), chosen.clone()));
                winning_chunks.push(chosen);
                continue;
            }

            let c_rom = romaji_fallback::hiragana_to_canonical_romaji(c_yomi);
            let targets: Vec<String> = contenders.iter().map(|p| p.surface.clone()).collect();
            let raw_scores = self.score_candidates_cached(&c_rom, &targets);
            let adj_scores: Vec<f32> = raw_scores
                .into_iter()
                .zip(targets.iter())
                .map(|(lp, surf)| {
                    lp + (count_cjk_kanji(surf) as f32) * KANJI_BYTE_ENTROPY_COMPENSATION_NATS
                })
                .collect();
            let max_adj = adj_scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);

            let is_non_final_chunk = c_idx + 1 < num_chunks;
            let prev_displayed = if apply_hysteresis && is_non_final_chunk {
                prev_segments
                    .get(c_idx)
                    .filter(|(py, _)| py == c_yomi)
                    .map(|(_, ps)| ps.as_str())
            } else {
                None
            };

            let mut ranked_local: Vec<(usize, f32)> = contenders
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let mozc_nats = -(p.total_cost as f32) / MOZC_COST_PER_NAT;
                    let n_bonus = if max_adj.is_finite() {
                        (adj_scores[i] - max_adj).clamp(-6.0, 0.0) * NEURAL_RERANK_WEIGHT
                    } else {
                        0.0
                    };
                    let hyst_bonus = if prev_displayed == Some(p.surface.as_str()) {
                        PREFIX_HYSTERESIS_BONUS_NATS
                    } else {
                        0.0
                    };
                    (i, mozc_nats + n_bonus + hyst_bonus)
                })
                .collect();
            ranked_local.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

            let win_i = ranked_local[0].0;
            let win_score = ranked_local[0].1;
            let win_surf = contenders[win_i].surface.clone();
            new_live_segments.push((c_yomi.clone(), win_surf.clone()));
            winning_chunks.push(win_surf);

            if let Some(&(second_i, second_score)) = ranked_local.get(1) {
                runner_ups.push((
                    c_idx,
                    contenders[second_i].surface.clone(),
                    (win_score - second_score).max(0.0),
                ));
            }
        }

        if apply_hysteresis {
            self.last_live_segments = new_live_segments;
        }

        let mut out: Vec<String> = Vec::with_capacity(paths.len() + runner_ups.len() + 1);
        push_unique(&mut out, winning_chunks.concat());

        runner_ups.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
        for (c_idx, alt_surf, _) in runner_ups {
            let mut variant = winning_chunks.clone();
            variant[c_idx] = alt_surf;
            push_unique(&mut out, variant.concat());
        }

        for p in paths {
            push_unique(&mut out, p.surface.clone());
        }
        out
    }
}

fn promote_candidate(
    clause: &mut BunsetsuClause,
    reading: &str,
    surface: String,
    session: &ImeSession,
) {
    if let Some(pos) = clause.candidates.iter().position(|x| x == &surface) {
        let s = clause.candidates.remove(pos);
        let a = if pos < clause.annotations.len() {
            clause.annotations.remove(pos)
        } else {
            session.annotate_single_candidate(reading, &s, &[], None)
        };
        clause.candidates.insert(0, s);
        clause.annotations.insert(0, a);
    } else {
        let a = session.annotate_single_candidate(reading, &surface, &[], None);
        clause.candidates.insert(0, surface);
        clause.annotations.insert(0, a);
    }
    clause.selected_idx = 0;
}

fn apply_punctuation_style(s: &str, style: PunctuationStyle) -> String {
    if style == PunctuationStyle::ToutenKuten {
        return s.to_string();
    }
    let comma = style.comma();
    let period = style.period();
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '、' => out.push(comma),
            '。' => out.push(period),
            other => out.push(other),
        }
    }
    out
}

fn trailing_pending_romaji_tail(s: &str) -> &str {
    let mut cut = s.len();
    for (idx, ch) in s.char_indices().rev() {
        if ch.is_ascii_lowercase() && !matches!(ch, 'a' | 'i' | 'u' | 'e' | 'o') {
            cut = idx;
        } else {
            break;
        }
    }
    &s[cut..]
}

fn katakana_to_hiragana_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let cp = ch as u32;
        if (0x30A1..=0x30F6).contains(&cp)
            && let Some(h) = char::from_u32(cp - 0x60)
        {
            out.push(h);
        } else {
            out.push(ch);
        }
    }
    out
}

fn katakana_to_hiragana_if_kana(s: &str) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let cp = ch as u32;
        if (0x30A1..=0x30F6).contains(&cp) {
            out.push(char::from_u32(cp - 0x60).unwrap_or(ch));
        } else if (0x3040..=0x309F).contains(&cp) || ch == 'ー' {
            out.push(ch);
        } else {
            return None;
        }
    }
    Some(out)
}

fn byte_index_of_char(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(b, _)| b)
}

fn utf8_tail_slice(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
}

fn utf8_head_slice(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn z_symbol_variants(raw: &str) -> Option<&'static [&'static str]> {
    if raw.len() != 2 {
        return None;
    }
    let b = raw.as_bytes();
    if !b[0].eq_ignore_ascii_case(&b'z') {
        return None;
    }
    match (b[1] as char).to_ascii_lowercase() {
        'h' => Some(&["←", "⇐", "⟵", "◀", "<-"]),
        'j' => Some(&["↓", "⇓", "▼", "⬇"]),
        'k' => Some(&["↑", "⇑", "▲", "⬆"]),
        'l' => Some(&["→", "⇒", "➔", "⟶", "▶", "->"]),
        '[' => Some(&["『", "【", "《", "〔", "「"]),
        ']' => Some(&["』", "】", "》", "〕", "」"]),
        ',' => Some(&["‥", "・・", ".."]),
        '.' => Some(&["…", "・・・", "..."]),
        '/' => Some(&["・", "／", "･"]),
        '-' => Some(&["〜", "～", "ー", "―", "─"]),
        _ => None,
    }
}

fn canonical_brand_casing(raw_lower: &str) -> Option<&'static str> {
    match raw_lower.to_ascii_lowercase().as_str() {
        "github" => Some("GitHub"),
        "gitlab" => Some("GitLab"),
        "google" => Some("Google"),
        "youtube" => Some("YouTube"),
        "chatgpt" => Some("ChatGPT"),
        "openai" => Some("OpenAI"),
        "claude" => Some("Claude"),
        "gemini" => Some("Gemini"),
        "windows" => Some("Windows"),
        "macos" => Some("macOS"),
        "linux" => Some("Linux"),
        "nixos" => Some("NixOS"),
        "iphone" => Some("iPhone"),
        "ipad" => Some("iPad"),
        "vscode" => Some("VSCode"),
        "rust" => Some("Rust"),
        "python" => Some("Python"),
        "typescript" => Some("TypeScript"),
        "javascript" => Some("JavaScript"),
        "halfcut" => Some("Halfcut"),
        "meltype" => Some("Meltype"),
        "azookey" => Some("azooKey"),
        _ => None,
    }
}

fn group_segments_into_chunks(
    segments: &[crate::lattice::LatticeSegment],
    max_chars: usize,
) -> Vec<(String, String)> {
    let mut chunks = Vec::new();
    let mut cur_yomi = String::new();
    let mut cur_surf = String::new();
    let mut cur_chars = 0usize;

    for seg in segments {
        let is_isolated_symbol = seg.reading == seg.surface
            && seg.reading.chars().count() == 1
            && matches!(
                seg.reading.chars().next(),
                Some(
                    '←' | '↓'
                        | '↑'
                        | '→'
                        | '⇒'
                        | '⇐'
                        | '『'
                        | '』'
                        | '‥'
                        | '…'
                        | '・'
                        | '〜'
                )
            );
        if seg.reading.is_ascii() || is_isolated_symbol {
            if !cur_yomi.is_empty() {
                chunks.push((std::mem::take(&mut cur_yomi), std::mem::take(&mut cur_surf)));
                cur_chars = 0;
            }
            chunks.push((seg.reading.clone(), seg.surface.clone()));
            continue;
        }

        let seg_chars = seg.reading.chars().count();
        if cur_chars > 0 && cur_chars + seg_chars > max_chars {
            chunks.push((std::mem::take(&mut cur_yomi), std::mem::take(&mut cur_surf)));
            cur_chars = 0;
        }
        cur_yomi.push_str(&seg.reading);
        cur_surf.push_str(&seg.surface);
        cur_chars += seg_chars;
    }
    if !cur_yomi.is_empty() {
        chunks.push((cur_yomi, cur_surf));
    }
    chunks
}

#[inline]
fn count_cjk_kanji(s: &str) -> usize {
    s.chars()
        .filter(|&c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || c == '々')
        .count()
}

#[inline]
fn is_printable_ascii(c: char) -> bool {
    ('!'..='~').contains(&c)
}

#[inline]
fn push_unique(list: &mut Vec<String>, item: String) {
    if !item.is_empty() && !list.contains(&item) {
        list.push(item);
    }
}

fn is_explicit_special_syntax(raw: &str, yomi: &str, special: &[SpecialCandidate]) -> bool {
    if special.is_empty() {
        return false;
    }
    let trimmed = raw.trim();
    if trimmed.starts_with('=')
        || trimmed.starts_with("u+")
        || trimmed.starts_with("U+")
        || special.first().is_some_and(|s| {
            s.annotation == "[計算]"
                || s.annotation.starts_with("[Unicode")
                || s.annotation == "[郵便番号]"
        })
    {
        return true;
    }
    matches!(
        yomi,
        "えもじ"
            | "かお"
            | "きごう"
            | "やじるし"
            | "ぎりしゃ"
            | "たんい"
            | "かっこ"
            | "おんぷ"
            | "ひづけ"
            | "じこく"
            | "まるいち"
            | "まるに"
            | "まるさん"
            | "まるし"
            | "まるよん"
            | "まるご"
            | "まるろく"
            | "まるなな"
            | "まるしち"
            | "まるはち"
            | "まるきゅう"
            | "まるじゅう"
    )
}

fn insert_special_after_top1(deduped: &mut Vec<String>, special: &[SpecialCandidate]) {
    let mut insert_pos = usize::from(!deduped.is_empty());
    for sp in special {
        if sp.surface.is_empty() || deduped.contains(&sp.surface) {
            continue;
        }
        deduped.insert(insert_pos, sp.surface.clone());
        insert_pos += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_engine_with_konnnichiha_helper_check() {
        assert_eq!(
            romaji_fallback::romaji_to_hiragana_best_effort("konnnichiha"),
            "こんにちは"
        );
    }

    fn make_engine_with_konnichiha() -> HalfcutEngine {
        let mut engine = HalfcutEngine::new_random_micro(42);
        engine.commit_clause(b"konnnichiha", "今日は");
        engine.reset_session();
        engine
    }

    fn make_mini_test_dict() -> Arc<MozcLatticeDict> {
        // 5-POS grammar: 0 = BOS/EOS/ASCII, 1 = Noun, 2 = Particle, 3 = Verb/Pred, 4 = Interjection
        let num_pos = 5;
        let mut conn = vec![1200i16; num_pos * num_pos];
        let set_c = |m: &mut [i16], r: usize, l: usize, c: i16| m[r * num_pos + l] = c;
        set_c(&mut conn, 0, 1, 80);
        set_c(&mut conn, 1, 2, 60);
        set_c(&mut conn, 2, 0, 60);
        set_c(&mut conn, 0, 2, 80);
        set_c(&mut conn, 2, 1, 80);
        set_c(&mut conn, 2, 3, 80);
        set_c(&mut conn, 1, 0, 60);
        set_c(&mut conn, 3, 0, 60);
        set_c(&mut conn, 0, 4, 50);
        set_c(&mut conn, 4, 0, 50);

        Arc::new(MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("きょう", 1, 1, 200, "今日"),
                ("は", 2, 2, 100, "は"),
                ("で", 2, 2, 100, "で"),
                ("けんさく", 1, 1, 220, "検索"),
                ("あした", 1, 1, 200, "明日"),
                ("の", 2, 2, 100, "の"),
                ("を", 2, 2, 100, "を"),
                ("ついか", 1, 1, 220, "追加"),
                ("って", 4, 4, 50, "って"),
            ],
        ))
    }

    fn make_bunsetsu_test_dict() -> Arc<MozcLatticeDict> {
        let num_pos = 2650;
        let mut conn = vec![600i16; num_pos * num_pos];
        let set_c = |m: &mut [i16], r: usize, l: usize, c: i16| m[r * num_pos + l] = c;
        // 1851 = Noun general, 283 = Particle `は`, 172 = Aux `です`, 2597 = Prefix `お`
        set_c(&mut conn, 0, 1851, 50);
        set_c(&mut conn, 0, 2597, 50);
        set_c(&mut conn, 2597, 1851, 20);
        set_c(&mut conn, 1851, 283, 20);
        set_c(&mut conn, 283, 1851, 50);
        set_c(&mut conn, 283, 2597, 50);
        set_c(&mut conn, 1851, 172, 20);
        set_c(&mut conn, 172, 0, 20);
        set_c(&mut conn, 1851, 0, 50);

        Arc::new(MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("きょう", 1851, 1851, 100, "今日"),
                ("きょうは", 1851, 1851, 900, "今日は別"),
                ("は", 283, 283, 10, "は"),
                ("お", 2597, 2597, 10, "お"),
                ("てんき", 1851, 1851, 100, "天気"),
                ("てんき", 1851, 1851, 250, "転機"),
                ("てんき", 1851, 1851, 400, "電気"),
                ("です", 172, 172, 10, "です"),
                ("いぎ", 1851, 1851, 100, "意義"),
                ("いぎ", 1851, 1851, 150, "異議"),
                ("さいとう", 1851, 1851, 100, "斎藤"),
                ("さいとう", 1851, 1851, 120, "斉藤"),
                ("さいとう", 1851, 1851, 140, "齋藤"),
                ("あき", 1851, 1851, 100, "秋"),
                ("あ", 1851, 1851, 200, "亜"),
                ("き", 1851, 1851, 200, "木"),
                ("きは", 1851, 1851, 300, "気は"),
                ("きょうはお", 1851, 1851, 200, "今日はお"),
            ],
        ))
    }

    #[test]
    fn idle_passthrough_for_non_printable_and_controls() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        assert_eq!(session.handle_key(KeyInput::Space), ImeOutcome::PassThrough);
        assert_eq!(session.view().phase, ImePhase::Idle);
    }

    #[test]
    fn composing_displays_clean_hiragana_and_enter_commits_tte_directly() {
        let mut session =
            ImeSession::with_dictionary(make_engine_with_konnichiha(), Some(make_mini_test_dict()));
        for ch in "tte".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "って");
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "って");
    }

    #[test]
    fn live_kanji_conversion_and_auto_jpen_work_without_pressing_space() {
        let mut session = ImeSession::with_dictionary(
            HalfcutEngine::new_random_micro(7),
            Some(make_mini_test_dict()),
        );

        // 1. Mixed JP + EN live conversion (`kyouhagoogledekensaku` -> `今日はgoogleで検索` on Enter!)
        for ch in "kyouhagoogledekensaku".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "今日はgoogleで検索");
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "今日はgoogleで検索");

        // 2. Spaced English sentence (`I want to go` using Space directly without toggling IME!)
        for ch in "I want to go".chars() {
            let key = if ch == ' ' {
                KeyInput::Space
            } else {
                KeyInput::Char(ch)
            };
            session.handle_key(key);
        }
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "I want to go");
        let ImeOutcome::Committed { text: en_text, .. } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed");
        };
        assert_eq!(en_text, "I want to go");

        // 3. Step-back Escape: 1st Escape reverts live Kanji `今日は` -> Hiragana `きょうは`,
        //    and Enter commits `きょうは`!
        for ch in "kyouha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "今日は");
        let ImeOutcome::Updated(step_back) = session.handle_key(KeyInput::Escape) else {
            panic!("expected step-back Updated");
        };
        assert_eq!(step_back.display_preedit, "きょうは");
        let ImeOutcome::Committed {
            text: hira_commit, ..
        } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Hiragana commit");
        };
        assert_eq!(hira_commit, "きょうは");
    }

    #[test]
    fn f10_transliterates_to_raw_ascii_and_teaches_zbt_english_for_next_time() {
        let mut session = ImeSession::with_dictionary(
            HalfcutEngine::new_random_micro(9),
            Some(make_mini_test_dict()),
        );

        // Out-of-dictionary lowercase brand/company name `"mycorp"` taught once via F10 + Enter
        for ch in "mycorp".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::F10);
        assert_eq!(session.view().display_preedit, "mycorp");
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "mycorp");

        // Next time `"kyouhamycorpwotsuika"` is typed, `"mycorp"` is automatically recognized as English!
        for ch in "kyouhamycorpwotsuika".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "今日はmycorpを追加");
    }

    #[test]
    fn composing_space_tab_cycling_and_enter_commit() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "こんにちは");
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "今日は");
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "こんにちは");
        session.handle_key(KeyInput::Tab);
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "コンニチハ");
    }

    #[test]
    fn selecting_next_letter_auto_commits_and_starts_new_preedit() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let ImeOutcome::Committed { text, view } = session.handle_key(KeyInput::Char('a')) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "今日は");
        assert_eq!(view.raw_preedit, "a");
        assert_eq!(view.display_preedit, "あ");
    }

    #[test]
    fn candidate_index_commits_immediately() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let last_idx = session.view().candidates.len() - 1;
        let ImeOutcome::Committed { text, .. } =
            session.handle_key(KeyInput::CandidateIndex(last_idx))
        else {
            panic!("expected Committed");
        };
        assert_eq!(text, "konnnichiha");
    }

    #[test]
    fn backspace_from_selecting_to_composing_to_empty_idle() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        session.handle_key(KeyInput::Char('k'));
        session.handle_key(KeyInput::Char('a'));
        session.handle_key(KeyInput::Space);
        session.handle_key(KeyInput::Backspace);
        assert_eq!(session.view().phase, ImePhase::Composing);
        session.handle_key(KeyInput::Backspace);
        session.handle_key(KeyInput::Backspace);
        assert_eq!(session.view().phase, ImePhase::Idle);
    }

    #[test]
    fn escape_cancels_composing_and_reverts_selecting() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        session.handle_key(KeyInput::Char('k'));
        session.handle_key(KeyInput::Char('a'));
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().phase, ImePhase::Selecting);

        let ImeOutcome::Updated(v1) = session.handle_key(KeyInput::Escape) else {
            panic!("expected Updated back to Composing");
        };
        assert_eq!(v1.phase, ImePhase::Composing);
        assert_eq!(v1.display_preedit, "か");

        let ImeOutcome::Cancelled(v2) = session.handle_key(KeyInput::Escape) else {
            panic!("expected Cancelled");
        };
        assert_eq!(v2.phase, ImePhase::Idle);
    }

    #[test]
    fn max_preedit_bytes_auto_commits_before_overflow() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        for _ in 0..MAX_PREEDIT_BYTES {
            session.handle_key(KeyInput::Char('a'));
        }
        let out = session.handle_key(KeyInput::Char('b'));
        assert!(matches!(out, ImeOutcome::Committed { .. }));
    }

    #[test]
    fn english_space_overflow_preserves_trailing_space() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        session.handle_key(KeyInput::Char('a'));
        session.handle_key(KeyInput::F10);
        for _ in 1..MAX_PREEDIT_BYTES {
            session.handle_key(KeyInput::Char('a'));
        }
        assert_eq!(session.view().raw_preedit.len(), MAX_PREEDIT_BYTES);
        let ImeOutcome::Committed { text, view } = session.handle_key(KeyInput::Space) else {
            panic!("expected Committed on space overflow");
        };
        assert_eq!(text.len(), MAX_PREEDIT_BYTES + 1);
        assert!(text.ends_with(' '));
        assert_eq!(view.phase, ImePhase::Idle);
    }

    #[test]
    fn ascii_identifier_fallback_is_preserved_and_deduped() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        for ch in "kntw".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().candidates, vec!["kntw".to_string()]);
    }

    #[test]
    fn partial_vowel_omission_live_conversion_and_meltype_forced_modes() {
        let num_pos = 6;
        let mut conn = vec![1600i16; num_pos * num_pos];
        let set_c = |m: &mut [i16], r: usize, l: usize, c: i16| m[r * num_pos + l] = c;
        set_c(&mut conn, 0, 1, 60);
        set_c(&mut conn, 1, 2, 60);
        set_c(&mut conn, 2, 3, 60);
        set_c(&mut conn, 3, 4, 60);
        set_c(&mut conn, 4, 0, 60);
        set_c(&mut conn, 0, 5, 60);
        set_c(&mut conn, 5, 0, 60);

        let dict = Arc::new(MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("あんまり", 1, 1, 200, "あんまり"),
                ("すごく", 2, 2, 180, "すごく"),
                ("は", 3, 3, 0, "は"),
                ("は", 5, 5, 600, "刃"),
                ("ない", 4, 4, 0, "ない"),
                ("にほんご", 5, 5, 220, "日本語"),
                ("めいん", 5, 5, 300, "メイン"),
                ("まいん", 5, 5, 320, "マイン"),
            ],
        ));

        let mut session =
            ImeSession::with_dictionary(HalfcutEngine::new_random_micro(11), Some(dict));

        // 1. Live conversion of partial vowel-omission `anmrsgkhni` -> `あんまりすごくはない`!
        for ch in "anmrsgkhni".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "あんまりすごくはない");
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "あんまりすごくはない");

        // 2. Sticky Forced Kana (`F6` / `Ctrl+J`)
        for ch in "google".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "google");
        session.handle_key(KeyInput::F6);
        assert_eq!(session.view().phase, ImePhase::Composing);
        for ch in "de".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert!(session.view().display_preedit.ends_with("で"));
        let _ = session.handle_key(KeyInput::Enter);

        // 3. Sticky Forced English (`F10`) & Mid-Composition `TogglePreeditLang`
        for ch in "nihon".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::TogglePreeditLang);
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "nihon");
        session.handle_key(KeyInput::Char('g'));
        session.handle_key(KeyInput::Char('o'));
        assert_eq!(session.view().display_preedit, "nihongo");
        session.handle_key(KeyInput::TogglePreeditLang);
        assert_eq!(session.view().display_preedit, "日本語");
        let ImeOutcome::Committed { text: jp_flip, .. } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed");
        };
        assert_eq!(jp_flip, "日本語");

        // 4. Forced Japanese (`ForceJapanese`) overrides auto-English (`main` -> `マイン`)
        for ch in "main".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::ForceJapanese);
        assert_eq!(session.view().display_preedit, "マイン");
        let ImeOutcome::Committed {
            text: forced_jp, ..
        } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed");
        };
        assert_eq!(forced_jp, "マイン");

        // 5. `zl` live-display arrow (`→`) and cycle `⇒` on Space
        for ch in "zl".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "→");
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "→");
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "⇒");
        let ImeOutcome::Committed {
            text: dbl_arrow, ..
        } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed");
        };
        assert_eq!(dbl_arrow, "⇒");

        // 6. Repeated `F10` cycles `as-typed -> UPPER -> Title` and `CommitAscii`
        for ch in "halfcut".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::F10);
        assert_eq!(session.view().display_preedit, "halfcut");
        session.handle_key(KeyInput::F10);
        assert_eq!(session.view().display_preedit, "HALFCUT");
        session.handle_key(KeyInput::F10);
        assert_eq!(session.view().display_preedit, "Halfcut");
        let ImeOutcome::Committed { text: title_en, .. } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed");
        };
        assert_eq!(title_en, "Halfcut");

        for ch in "neovim".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        let ImeOutcome::Committed {
            text: one_stroke_en,
            ..
        } = session.handle_key(KeyInput::CommitAscii)
        else {
            panic!("expected immediate CommitAscii");
        };
        assert_eq!(one_stroke_en, "neovim");
        assert_eq!(session.view().phase, ImePhase::Idle);

        // 7. Interactive CLI & parent-directory typing (`cd ..`, `../`)
        session.handle_key(KeyInput::Char('c'));
        session.handle_key(KeyInput::Char('d'));
        assert_eq!(session.view().display_preedit, "cd");
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "cd ");
        session.handle_key(KeyInput::Char('.'));
        assert_eq!(session.view().display_preedit, "cd .");
        session.handle_key(KeyInput::Char('.'));
        assert_eq!(session.view().display_preedit, "cd ..");
        let ImeOutcome::Committed { text: cd_up, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed on cd ..");
        };
        assert_eq!(cd_up, "cd ..");

        session.handle_key(KeyInput::Char('.'));
        assert_eq!(session.view().display_preedit, "。");
        session.handle_key(KeyInput::Char('.'));
        assert_eq!(session.view().display_preedit, "..");
        session.handle_key(KeyInput::Char('/'));
        assert_eq!(session.view().display_preedit, "../");
        let ImeOutcome::Committed {
            text: parent_rel, ..
        } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed on ../");
        };
        assert_eq!(parent_rel, "../");
    }

    #[test]
    fn teach_commit_overrides_prior_commit_and_injects_into_multiword_lattice() {
        let dict = Arc::new(MozcLatticeDict::from_in_memory(
            2,
            vec![0i16; 4],
            vec![
                ("がろあ", 1, 1, 3000, "ガロア"),
                ("かわかみ", 1, 1, 2000, "川神"),
                ("の", 1, 1, 1500, "の"),
                ("りろん", 1, 1, 2500, "理論"),
            ],
        ));
        let mut session =
            ImeSession::with_dictionary(HalfcutEngine::new_random_micro(55), Some(dict));

        session.commit_explicit("kawakami", "川神");
        session.teach_commit("kawakami", "川上");
        assert_eq!(session.convert_once("kawakami", 3)[0], "川上");

        session.teach_commit("garoa", "Galois");
        assert_eq!(session.convert_once("garoa", 3)[0], "Galois");
        assert_eq!(session.convert_once("garoanoriron", 3)[0], "Galoisの理論");

        let restored = session.restore_preedit("garoanorironn");
        assert_eq!(restored.phase, ImePhase::Composing);
        assert_eq!(restored.display_preedit, "Galoisの理論");
    }

    #[test]
    fn forced_kana_katakana_trailing_n_uppercase_one_stroke_commits_and_persistent_mode() {
        let dict = Arc::new(MozcLatticeDict::from_in_memory(
            2,
            vec![0i16; 4],
            vec![
                ("にほん", 1, 1, 1200, "日本"),
                ("にほんご", 1, 1, 1100, "日本語"),
            ],
        ));
        let mut session =
            ImeSession::with_dictionary(HalfcutEngine::new_random_micro(77), Some(dict));

        for ch in "nihon".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::F6);
        assert_eq!(session.view().display_preedit, "にほん");
        session.handle_key(KeyInput::F7);
        assert_eq!(session.view().display_preedit, "ニホン");
        session.handle_key(KeyInput::F8);
        assert_eq!(session.view().display_preedit, "ﾆﾎﾝ");
        session.handle_key(KeyInput::F6);
        session.handle_key(KeyInput::Char('a'));
        assert_eq!(session.view().display_preedit, "にほな");
        let _ = session.handle_key(KeyInput::Enter);

        for ch in "NIHONGO".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::F6);
        assert_eq!(session.view().display_preedit, "にほんご");
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().phase, ImePhase::Selecting);
        assert_eq!(session.view().candidates[0], "にほんご");
        assert!(session.view().candidates.contains(&"日本語".to_string()));
        let _ = session.handle_key(KeyInput::Enter);

        for ch in "nihon".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        let ImeOutcome::Committed { text: c_hira, .. } =
            session.handle_key(KeyInput::CommitHiragana)
        else {
            panic!("expected CommitHiragana");
        };
        assert_eq!(c_hira, "にほん");

        for ch in "nihon".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        let ImeOutcome::Committed { text: c_kata, .. } =
            session.handle_key(KeyInput::CommitKatakana)
        else {
            panic!("expected CommitKatakana");
        };
        assert_eq!(c_kata, "ニホン");

        session.set_forced_input_mode(ForcedInputMode::Hiragana);
        for ch in "google".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "ごおgぇ");
        let _ = session.handle_key(KeyInput::Enter);

        session.set_forced_input_mode(ForcedInputMode::Katakana);
        for ch in "nihongo".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "ニホンゴ");
        session.handle_key(KeyInput::Space);
        assert!(session.view().candidates.contains(&"日本語".to_string()));
        let _ = session.handle_key(KeyInput::Enter);
    }

    #[test]
    fn composing_cursor_movement_mid_insert_delete_and_caret_pos() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        for ch in "akasa".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "あかさ");
        assert_eq!(session.view().caret_pos, 3);

        // Move left twice in raw_preedit ("akasa" -> cursor at 3 = "aka")
        session.handle_key(KeyInput::Left);
        session.handle_key(KeyInput::Left);
        assert_eq!(session.view().caret_pos, 2);

        // Insert "i" at cursor -> "akaisa" -> "あかいさ"
        session.handle_key(KeyInput::Char('i'));
        assert_eq!(session.view().raw_preedit, "akaisa");
        assert_eq!(session.view().display_preedit, "あかいさ");
        assert_eq!(session.view().caret_pos, 3);

        // Backspace removes 'i' -> "akasa"
        session.handle_key(KeyInput::Backspace);
        assert_eq!(session.view().raw_preedit, "akasa");
        assert_eq!(session.view().display_preedit, "あかさ");

        // Home + Delete removes leading 'a' -> "kasa" ("かさ")
        session.handle_key(KeyInput::Home);
        assert_eq!(session.view().caret_pos, 0);
        session.handle_key(KeyInput::Delete);
        assert_eq!(session.view().raw_preedit, "kasa");
        assert_eq!(session.view().display_preedit, "かさ");
        assert_eq!(session.view().caret_pos, 0);

        // End moves caret to end
        session.handle_key(KeyInput::End);
        assert_eq!(session.view().caret_pos, 2);

        // Up/Down with no predictions consumes key in Composing without leaking
        assert!(matches!(
            session.handle_key(KeyInput::Up),
            ImeOutcome::Updated(_)
        ));
        assert!(matches!(
            session.handle_key(KeyInput::Down),
            ImeOutcome::Updated(_)
        ));
    }

    #[test]
    fn multi_bunsetsu_focus_resize_f6_f7_and_partial_commit() {
        let mut session = ImeSession::with_dictionary(
            HalfcutEngine::new_random_micro(13),
            Some(make_bunsetsu_test_dict()),
        );
        for ch in "kyouhaotennkidesu".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v = session.view();
        assert_eq!(v.phase, ImePhase::Selecting);
        assert_eq!(v.segments.len(), 2);
        assert_eq!(v.segments[0].reading, "きょうは");
        assert_eq!(v.segments[1].reading, "おてんきです");
        assert_eq!(v.focused_segment, 0);

        // Move focus right -> second bunsetsu
        session.handle_key(KeyInput::Right);
        assert_eq!(session.view().focused_segment, 1);
        assert!(session.view().candidates.contains(&"おてんきです".to_string()));

        // F7 on focused bunsetsu only katakana-izes the second segment!
        session.handle_key(KeyInput::F7);
        assert_eq!(session.view().segments[0].display, "今日は");
        assert_eq!(session.view().segments[1].display, "オテンキデス");

        // Move back left, ShiftLeft shrinks "きょうは" -> "きょう" + "はおてんきです"
        session.handle_key(KeyInput::Left);
        assert_eq!(session.view().focused_segment, 0);
        session.handle_key(KeyInput::ShiftLeft);
        assert_eq!(session.view().segments[0].reading, "きょう");

        // ShiftRight expands back by 1 char -> "きょうは"
        session.handle_key(KeyInput::ShiftRight);
        assert_eq!(session.view().segments[0].reading, "きょうは");

        // PartialCommit commits 0..=focused_segment and keeps remaining bunsetsu in Selecting
        let ImeOutcome::Committed { text, view } = session.handle_key(KeyInput::PartialCommit)
        else {
            panic!("expected partial commit");
        };
        assert_eq!(text, "今日は");
        assert_eq!(view.phase, ImePhase::Selecting);
        assert_eq!(view.focused_segment, 0);
        assert!(!view.segments.is_empty());

        // Commit remaining
        let ImeOutcome::Committed { text: rest, view: end_view } =
            session.handle_key(KeyInput::Enter)
        else {
            panic!("expected final commit");
        };
        assert!(!rest.is_empty());
        assert_eq!(end_view.phase, ImePhase::Idle);
    }

    #[test]
    fn exact_reading_expands_over_100_kanji_with_paging() {
        let num_pos = 2;
        let conn = vec![0i16; num_pos * num_pos];
        let surfaces: Vec<String> = (0..130).map(|i| format!("漢{i}")).collect();
        let rows: Vec<(&str, u16, u16, i16, &str)> = surfaces
            .iter()
            .enumerate()
            .map(|(i, s)| ("かん", 1, 1, (i as i16) * 10, s.as_str()))
            .collect();
        let dict = Arc::new(MozcLatticeDict::from_in_memory(num_pos, conn, rows));
        let mut session =
            ImeSession::with_dictionary(HalfcutEngine::new_random_micro(21), Some(dict));

        for ch in "kann".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v = session.view();
        assert_eq!(v.phase, ImePhase::Selecting);
        assert!(v.candidates.len() >= 128, "got {}", v.candidates.len());
        assert_eq!(v.candidate_annotations.len(), v.candidates.len());
        assert_eq!(v.selected_idx, 0);

        // PageDown / PageUp advance by `candidates_per_page` (default 9)
        session.handle_key(KeyInput::PageDown);
        assert_eq!(session.view().selected_idx, 9);
        session.handle_key(KeyInput::PageDown);
        assert_eq!(session.view().selected_idx, 18);
        session.handle_key(KeyInput::PageUp);
        assert_eq!(session.view().selected_idx, 9);
        session.handle_key(KeyInput::PageUp);
        assert_eq!(session.view().selected_idx, 0);
    }

    #[test]
    fn homophone_and_user_lexicon_annotations_respect_priority_and_toggle() {
        let mut session = ImeSession::with_dictionary(
            HalfcutEngine::new_random_micro(23),
            Some(make_bunsetsu_test_dict()),
        );
        session.user_lexicon_mut().add_entry(
            "saitou",
            "さいとう",
            "斎藤",
            UserPos::ProperNoun,
            "取引先",
        );

        for ch in "igi".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v = session.view();
        let idx1 = v.candidates.iter().position(|c| c == "意義").unwrap();
        let idx2 = v.candidates.iter().position(|c| c == "異議").unwrap();
        assert_eq!(v.candidate_annotations[idx1], "意味・価値");
        assert_eq!(v.candidate_annotations[idx2], "反対・不服");
        let _ = session.handle_key(KeyInput::Escape);
        let _ = session.handle_key(KeyInput::Escape);

        // UserLexicon comment overrides built-in homophone annotation
        for ch in "saitou".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let vs = session.view();
        let s_idx = vs.candidates.iter().position(|c| c == "斎藤").unwrap();
        assert_eq!(vs.candidate_annotations[s_idx], "取引先");

        // Disabling `show_annotations` clears all annotation strings while preserving length
        let mut cfg = session.config().clone();
        cfg.show_annotations = false;
        session.set_config(cfg);
        let vs_off = session.view();
        assert_eq!(vs_off.candidate_annotations.len(), vs_off.candidates.len());
        assert!(vs_off.candidate_annotations.iter().all(|a| a.is_empty()));
    }

    #[test]
    fn prediction_candidates_and_tab_selection() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(31));
        for ch in "otsuka".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        let v = session.view();
        assert_eq!(v.phase, ImePhase::Composing);
        assert!(v.is_prediction);
        assert!(v.candidates.contains(&"お疲れ様です。".to_string()));
        assert_eq!(v.candidate_annotations.len(), v.candidates.len());

        // Tab jumps into prediction list; Enter commits the #1 prediction
        session.handle_key(KeyInput::Tab);
        assert_eq!(session.view().phase, ImePhase::Selecting);
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected prediction commit");
        };
        assert_eq!(text, "お疲れ様です。");
    }

    #[test]
    fn special_conversions_calc_unicode_date_postal_and_emoji() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(37));
        session.set_tz_offset_secs(9 * 3600);

        // Calculator (`=1+2` -> `3` `[計算]`)
        for ch in "=1+2".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v_calc = session.view();
        assert_eq!(v_calc.candidates[0], "3");
        assert_eq!(v_calc.candidate_annotations[0], "[計算]");
        let _ = session.handle_key(KeyInput::Enter);

        // Unicode (`U+3042` -> `あ` `[Unicode U+3042]`)
        for ch in "U+3042".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v_uni = session.view();
        assert_eq!(v_uni.candidates[0], "あ");
        assert_eq!(v_uni.candidate_annotations[0], "[Unicode U+3042]");
        let _ = session.handle_key(KeyInput::Enter);

        // Date (`きょう` -> contains `[日付]`)
        for ch in "kyou".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v_date = session.view();
        assert!(v_date.candidate_annotations.iter().any(|a| a == "[日付]"));
        let _ = session.handle_key(KeyInput::Enter);

        // Postal code (`100-0001` -> `東京都千代田区千代田`)
        for ch in "100-0001".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v_zip = session.view();
        assert!(v_zip.candidates.iter().any(|c| c == "東京都千代田区千代田"));
        let _ = session.handle_key(KeyInput::Enter);

        // Emoji (`はーと` -> `❤️`)
        for ch in "ha-to".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let v_emoji = session.view();
        assert!(v_emoji.candidates.iter().any(|c| c == "❤️"));
    }

    #[test]
    fn reconvert_undo_commit_delete_history_and_incognito() {
        let mut session = ImeSession::with_dictionary(
            HalfcutEngine::new_random_micro(41),
            Some(make_bunsetsu_test_dict()),
        );

        // Reconversion puts alternative homophones ahead of original surface
        let rv = session.reconvert("意義");
        assert_eq!(rv.phase, ImePhase::Selecting);
        assert_eq!(rv.raw_preedit, "いぎ");
        assert_eq!(rv.candidates[0], "異議");
        assert!(rv.candidates.contains(&"意義".to_string()));

        // Commit `異議`, verify last_committed_text & UndoCommit
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected commit");
        };
        assert_eq!(text, "異議");
        assert_eq!(session.last_committed_text(), Some("異議"));
        assert!(!session.user_history().lookup_exact("いぎ", 5).is_empty());

        let ImeOutcome::Updated(undone) = session.handle_key(KeyInput::UndoCommit) else {
            panic!("expected UndoCommit restore");
        };
        assert_eq!(undone.phase, ImePhase::Selecting);
        assert_eq!(undone.display_preedit, "異議");

        // Ctrl+Delete removes focused candidate from history & visible list immediately
        let ImeOutcome::Updated(after_del) = session.handle_key(KeyInput::DeleteHistory) else {
            panic!("expected Updated after DeleteHistory");
        };
        assert!(!after_del.candidates.contains(&"異議".to_string()));
        assert!(!session.user_history().lookup_exact("いぎ", 5).contains(&"異議".to_string()));
        let _ = session.handle_key(KeyInput::Escape);
        let _ = session.handle_key(KeyInput::Escape);

        // Incognito mode skips both UserHistory and ZBT episodic learning
        session.set_client_incognito(true);
        assert!(session.is_incognito());
        for ch in "tennki".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        let ImeOutcome::Committed { text: secret_txt, .. } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected commit in incognito");
        };
        assert!(
            matches!(secret_txt.as_str(), "天気" | "転機" | "電気"),
            "unexpected commit text: {secret_txt}"
        );
        assert!(session.user_history().lookup_exact("てんき", 5).is_empty());
        assert!(session.engine().lookup_episodic(b"tennki").is_empty());
        session.set_client_incognito(false);
    }

    #[test]
    fn jis_kana_input_with_dakuten_and_handakuten_composition() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(43));
        session.handle_key(KeyInput::KanaChar('か'));
        assert_eq!(session.view().display_preedit, "か");
        session.handle_key(KeyInput::KanaChar('゛'));
        assert_eq!(session.view().display_preedit, "が");
        session.handle_key(KeyInput::KanaChar('は'));
        session.handle_key(KeyInput::KanaChar('゜'));
        assert_eq!(session.view().display_preedit, "がぱ");
        assert_eq!(session.view().caret_pos, 2);

        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected commit");
        };
        assert_eq!(text, "がぱ");
    }

    #[test]
    fn client_session_snapshot_isolates_multiple_clients() {
        let mut session = ImeSession::with_dictionary(
            HalfcutEngine::new_random_micro(47),
            Some(make_bunsetsu_test_dict()),
        );

        // Client A composes "kyouha" with surrounding text
        session.set_surrounding_text("昨日は雨でしたが、", "");
        for ch in "kyouha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "今日は");
        let snap_a = session.take_client_snapshot();

        // Session is now clean Idle for Client B
        assert_eq!(session.view().phase, ImePhase::Idle);
        assert!(session.view().raw_preedit.is_empty());

        // Client B composes "igi" and enters Selecting
        for ch in "igi".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().phase, ImePhase::Selecting);
        let snap_b = session.take_client_snapshot();

        // Restore Client A -> exact preedit & phase preserved
        session.restore_client_snapshot(snap_a);
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "今日は");

        // Restore Client B -> exact Selecting state preserved
        session.restore_client_snapshot(snap_b);
        assert_eq!(session.view().phase, ImePhase::Selecting);
        assert_eq!(session.view().raw_preedit, "igi");
        assert!(session.view().candidates.contains(&"意義".to_string()));
    }
}
