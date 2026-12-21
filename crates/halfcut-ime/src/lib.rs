#![forbid(unsafe_code)]

//! Halfcut IME session state machine:
//! - Mode-less automatic Japanese/English recognition (`自動日英認識`: `今日はgoogleで検索`, `I want to go`)
//! - Flicker-free Live Kanji Conversion (`ライブ変換`: `>= 2` morae, consonant-tail hold, prefix hysteresis,
//!   and `O(1)` per-chunk `Galois-03a` neural score caching)
//! - Exact-reading & consonant-subsequence Mozc OSS + SCOWL (`HCDICT02`) Viterbi + Backward A* lattice
//!   (`anmrsgkhni` -> `あんまりすごくはない`, `nhng` -> `日本語`, `rgt` -> `ありがとう`)
//! - Meltype-style forced Kana / forced Japanese / forced English conversion (`F6`..`F10`, `Ctrl+J`/`K`/`L`/`;`,
//!   `無変換`, `変換`, mid-composition `半角/全角` JP ⇔ EN flip), `Shift+Space`, step-back `Escape`, & ZBT learning

pub mod jpen_segmenter;
pub mod lattice;
pub mod romaji_fallback;
pub mod user_lexicon;

pub use user_lexicon::{MAX_USER_LEXICON_ENTRIES, UserLexEntry, UserLexicon, UserReadingSpan};

use std::sync::Arc;

use halfcut_engine::{ConvertOptions, HalfcutEngine};

use crate::jpen_segmenter::{LearnedLangPref, SegmentedInput, segment_mixed_input};
use crate::lattice::{LatticePath, MozcLatticeDict};

pub const MAX_PREEDIT_BYTES: usize = 192;
const SHORTHAND_CONFIDENCE_FLOOR_PER_BYTE: f32 = -1.55;
const FALLBACK_CONFIDENCE_FLOOR_PER_BYTE: f32 = -2.80;
const MOZC_COST_PER_NAT: f32 = 650.0;
const NEURAL_RERANK_WEIGHT: f32 = 0.72;
const KANJI_BYTE_ENTROPY_COMPENSATION_NATS: f32 = 1.05;
const PREFIX_HYSTERESIS_BONUS_NATS: f32 = 0.35;
const MAX_NEURAL_RERANK_PATHS: usize = 6;
const MAX_CHUNK_READING_CHARS: usize = 10;
const CHUNK_AMBIGUITY_COST_WINDOW: i64 = 1_800;
const MAX_CHUNK_SCORE_CACHE_ENTRIES: usize = 128;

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

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ImePhase {
    Idle,
    Composing,
    Selecting,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ImeView {
    pub phase: ImePhase,
    pub raw_preedit: String,
    pub display_preedit: String,
    pub candidates: Vec<String>,
    pub selected_idx: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ImeOutcome {
    PassThrough,
    Updated(ImeView),
    Committed { text: String, view: ImeView },
    Cancelled(ImeView),
}

pub struct ImeSession {
    engine: HalfcutEngine,
    dict: Option<Arc<MozcLatticeDict>>,
    opts: ConvertOptions,
    live_conversion: bool,
    auto_jpen: bool,
    forced_input_mode: ForcedInputMode,
    phase: ImePhase,
    raw_preedit: String,
    display_preedit: String,
    candidates: Vec<String>,
    selected_idx: usize,
    hiragana_locked: bool,
    resolve_trailing_n_in_preview: bool,
    preedit_override: PreeditOverride,
    ends_with_english: bool,
    is_all_english: bool,
    last_stable_prefix: String,
    last_stable_surface: String,
    last_live_segments: Vec<(String, String)>,
    chunk_score_cache: Vec<(String, Vec<(String, f32)>)>,
    user_lexicon: UserLexicon,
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
            live_conversion: true,
            auto_jpen: true,
            forced_input_mode: ForcedInputMode::Auto,
            phase: ImePhase::Idle,
            raw_preedit: String::new(),
            display_preedit: String::new(),
            candidates: Vec::new(),
            selected_idx: 0,
            hiragana_locked: false,
            resolve_trailing_n_in_preview: false,
            preedit_override: PreeditOverride::Auto,
            ends_with_english: false,
            is_all_english: false,
            last_stable_prefix: String::new(),
            last_stable_surface: String::new(),
            last_live_segments: Vec::new(),
            chunk_score_cache: Vec::new(),
            user_lexicon: UserLexicon::new(),
        }
    }

    pub fn user_lexicon(&self) -> &UserLexicon {
        &self.user_lexicon
    }

    pub fn set_user_lexicon(&mut self, lexicon: UserLexicon) {
        self.user_lexicon = lexicon;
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
        self.live_conversion
    }

    pub fn set_live_conversion(&mut self, enabled: bool) {
        self.live_conversion = enabled;
        self.last_stable_prefix.clear();
        self.last_stable_surface.clear();
        if self.phase == ImePhase::Composing {
            self.update_composing_preview();
        }
    }

    pub const fn is_auto_jpen(&self) -> bool {
        self.auto_jpen
    }

    pub fn set_auto_jpen(&mut self, enabled: bool) {
        self.auto_jpen = enabled;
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
        if raw_trimmed.len() <= 64 && committed_text.len() <= 128 {
            self.engine
                .teach_clause(raw_trimmed.as_bytes(), committed_text);
        }
        let hira = romaji_fallback::romaji_to_hiragana_for_convert(raw_trimmed);
        if !hira.is_empty()
            && hira != raw_trimmed
            && !hira.chars().any(|c| c.is_ascii_alphabetic())
            && hira.len() <= 64
            && committed_text.len() <= 128
        {
            self.engine.teach_clause(hira.as_bytes(), committed_text);
        }
        self.clear_preedit_state();
    }

    /// Restores a previously suspended `raw_keys` preedit string (e.g. when `Esc` cancels the
    /// `Ctrl` double-tap feedback box so the user returns to their composition intact).
    pub fn restore_preedit(&mut self, raw_keys: &str) -> ImeView {
        self.clear_preedit_state();
        let clean: String = raw_keys
            .chars()
            .filter(|&c| is_printable_ascii(c) || c == ' ')
            .take(MAX_PREEDIT_BYTES)
            .collect();
        if !clean.is_empty() {
            self.phase = ImePhase::Composing;
            self.apply_default_forced_input_override();
            self.raw_preedit = clean;
            self.update_composing_preview();
        }
        self.view()
    }

    pub fn view(&self) -> ImeView {
        ImeView {
            phase: self.phase.clone(),
            raw_preedit: self.raw_preedit.clone(),
            display_preedit: self.display_preedit.clone(),
            candidates: self.candidates.clone(),
            selected_idx: self.selected_idx,
        }
    }

    pub fn reset_preedit(&mut self) -> ImeView {
        self.clear_preedit_state();
        self.view()
    }

    pub fn reset_all(&mut self) {
        self.clear_preedit_state();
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

    fn handle_idle(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                self.phase = ImePhase::Composing;
                self.resolve_trailing_n_in_preview = false;
                self.apply_default_forced_input_override();
                self.raw_preedit.push(c);
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            _ => ImeOutcome::PassThrough,
        }
    }

    fn handle_composing(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                self.resolve_trailing_n_in_preview = false;
                if self.raw_preedit.len() + c.len_utf8() > MAX_PREEDIT_BYTES {
                    let committed = self.resolve_composing_commit_text();
                    let raw = self.raw_preedit.clone();
                    self.commit_to_engine(&raw, &committed);
                    self.clear_preedit_state();
                    self.phase = ImePhase::Composing;
                    self.apply_default_forced_input_override();
                    self.raw_preedit.push(c);
                    self.update_composing_preview();
                    ImeOutcome::Committed {
                        text: committed,
                        view: self.view(),
                    }
                } else {
                    self.raw_preedit.push(c);
                    self.update_composing_preview();
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::Char(' ') => self.handle_composing(KeyInput::Space),
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Space => {
                // Mode-less or forced English continuation: when `ForceAscii` / `ForceFullAscii` is
                // active or the trailing span is an auto-detected English word/phrase (`I`, `git`,
                // `I want`), `Space` appends `' '` directly so English sentences continue seamlessly!
                let append_ascii_space = matches!(
                    self.preedit_override,
                    PreeditOverride::ForceAscii(_) | PreeditOverride::ForceFullAscii(_)
                ) || (self.preedit_override == PreeditOverride::Auto
                    && self.auto_jpen
                    && self.ends_with_english);
                if append_ascii_space {
                    if self.raw_preedit.len() + 1 > MAX_PREEDIT_BYTES {
                        let committed = self.resolve_composing_commit_text();
                        let raw = self.raw_preedit.clone();
                        self.commit_to_engine(&raw, &committed);
                        self.clear_preedit_state();
                        return ImeOutcome::Committed {
                            text: committed,
                            view: self.view(),
                        };
                    }
                    self.raw_preedit.push(' ');
                    self.update_composing_preview();
                    return ImeOutcome::Updated(self.view());
                }
                self.enter_selecting_at_first()
            }
            KeyInput::ShiftSpace | KeyInput::Tab => self.enter_selecting_at_first(),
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
                self.populate_selecting_candidates();
                self.commit_candidate_at(idx)
            }
            KeyInput::Backspace => {
                self.resolve_trailing_n_in_preview = false;
                self.raw_preedit.pop();
                if self.raw_preedit.is_empty() {
                    self.clear_preedit_state();
                } else {
                    self.update_composing_preview();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Enter => {
                let chosen = self.resolve_composing_commit_text();
                let raw = self.raw_preedit.clone();
                self.commit_to_engine(&raw, &chosen);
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
        }
    }

    fn handle_selecting(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                let committed = self.commit_current_selection();
                self.phase = ImePhase::Composing;
                self.resolve_trailing_n_in_preview = false;
                self.apply_default_forced_input_override();
                self.raw_preedit.push(c);
                self.update_composing_preview();
                ImeOutcome::Committed {
                    text: committed,
                    view: self.view(),
                }
            }
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Space | KeyInput::Tab => {
                if !self.candidates.is_empty() {
                    self.selected_idx = (self.selected_idx + 1) % self.candidates.len();
                }
                self.sync_display_preedit();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::ShiftSpace => {
                if !self.candidates.is_empty() {
                    self.selected_idx =
                        (self.selected_idx + self.candidates.len() - 1) % self.candidates.len();
                }
                self.sync_display_preedit();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::CommitHiragana
            | KeyInput::CommitKatakana
            | KeyInput::CommitHalfKatakana
            | KeyInput::CommitFullAscii
            | KeyInput::CommitAscii => self.commit_forced_mode_immediately(key),
            KeyInput::TogglePreeditLang => {
                self.phase = ImePhase::Composing;
                self.toggle_composing_language()
            }
            KeyInput::ForceJapanese => {
                if self.preedit_override != PreeditOverride::ForceJapanese {
                    self.preedit_override = PreeditOverride::ForceJapanese;
                    self.hiragana_locked = false;
                    self.invalidate_caches();
                    self.populate_selecting_candidates();
                    self.selected_idx = 0;
                    self.sync_display_preedit();
                } else if !self.candidates.is_empty() {
                    self.selected_idx = (self.selected_idx + 1) % self.candidates.len();
                    self.sync_display_preedit();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::F6 | KeyInput::F7 | KeyInput::F8 | KeyInput::F9 | KeyInput::F10 => {
                self.apply_transliteration_in_selecting(key)
            }
            KeyInput::CandidateIndex(idx) => self.commit_candidate_at(idx),
            KeyInput::Backspace => {
                self.phase = ImePhase::Composing;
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
                self.hiragana_locked = true;
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
        }
    }

    fn enter_selecting_at_first(&mut self) -> ImeOutcome {
        self.phase = ImePhase::Selecting;
        self.populate_selecting_candidates();
        self.selected_idx = 0;
        self.sync_display_preedit();
        ImeOutcome::Updated(self.view())
    }

    fn commit_forced_mode_immediately(&mut self, key: KeyInput) -> ImeOutcome {
        if self.raw_preedit.is_empty() {
            return ImeOutcome::PassThrough;
        }
        let chosen = match key {
            KeyInput::CommitHiragana => {
                romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true)
            }
            KeyInput::CommitKatakana => {
                let h = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
                jpen_segmenter::to_fullwidth_katakana(&h)
            }
            KeyInput::CommitHalfKatakana => {
                let h = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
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
        if was_non_japanese && self.live_conversion {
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
        let raw_is_all_lower = self
            .raw_preedit
            .chars()
            .filter(|c| c.is_ascii_alphabetic())
            .all(|c| c.is_ascii_lowercase());
        let full_hira = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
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
        self.populate_selecting_candidates();
        if let Some(existing_pos) = self.candidates.iter().position(|c| *c == target) {
            self.selected_idx = existing_pos;
        } else {
            self.candidates.insert(0, target);
            self.selected_idx = 0;
        }
        self.sync_display_preedit();
        ImeOutcome::Updated(self.view())
    }

    fn lookup_zbt_lang_pref(&self, lower_word: &str) -> Option<LearnedLangPref> {
        if let Some(top_surface) = self.user_lexicon.lookup_by_raw(lower_word).first() {
            if top_surface.eq_ignore_ascii_case(lower_word) {
                return Some(LearnedLangPref::English);
            }
            let hira = romaji_fallback::romaji_to_hiragana_for_convert(lower_word);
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
        let dict_ref = self.dict.as_deref();
        let use_auto_jpen = self.auto_jpen
            && !matches!(
                self.preedit_override,
                PreeditOverride::ForceHiragana
                    | PreeditOverride::ForceKatakana
                    | PreeditOverride::ForceHalfKatakana
                    | PreeditOverride::ForceJapanese
            );
        segment_mixed_input(raw, dict_ref, use_auto_jpen, |w| {
            self.lookup_zbt_lang_pref(w)
        })
    }

    fn resolve_composing_commit_text(&mut self) -> String {
        match self.preedit_override {
            PreeditOverride::ForceAscii(cycle) => return cycle.apply(&self.raw_preedit),
            PreeditOverride::ForceFullAscii(cycle) => {
                return jpen_segmenter::to_fullwidth_ascii(&cycle.apply(&self.raw_preedit));
            }
            PreeditOverride::ForceHiragana => {
                return romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
            }
            PreeditOverride::ForceKatakana => {
                let h = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
                return jpen_segmenter::to_fullwidth_katakana(&h);
            }
            PreeditOverride::ForceHalfKatakana => {
                let h = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
                return jpen_segmenter::to_halfwidth_katakana(&h);
            }
            PreeditOverride::Auto | PreeditOverride::ForceJapanese => {}
        }

        let seg = self.segment_current_preedit();
        if seg.is_all_english {
            return self.raw_preedit.clone();
        }
        if !self.live_conversion || self.hiragana_locked || self.dict.is_none() {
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

    fn update_composing_preview(&mut self) {
        if self.raw_preedit.is_empty() {
            self.display_preedit.clear();
            self.candidates.clear();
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
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceHiragana => {
                self.ends_with_english = false;
                self.is_all_english = false;
                let live_hira = if self.resolve_trailing_n_in_preview {
                    romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true)
                } else {
                    let lower = self.raw_preedit.to_ascii_lowercase();
                    let (_, tail, stable_hira) =
                        jpen_segmenter::split_japanese_pending_tail(&lower);
                    format!("{stable_hira}{tail}")
                };
                self.display_preedit.clone_from(&live_hira);
                self.candidates.clear();
                push_unique(&mut self.candidates, live_hira);
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceKatakana => {
                self.ends_with_english = false;
                self.is_all_english = false;
                let live_kata = if self.resolve_trailing_n_in_preview {
                    let h = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
                    jpen_segmenter::to_fullwidth_katakana(&h)
                } else {
                    let lower = self.raw_preedit.to_ascii_lowercase();
                    let (_, tail, stable_hira) =
                        jpen_segmenter::split_japanese_pending_tail(&lower);
                    format!(
                        "{}{}",
                        jpen_segmenter::to_fullwidth_katakana(&stable_hira),
                        tail
                    )
                };
                self.display_preedit.clone_from(&live_kata);
                self.candidates.clear();
                push_unique(&mut self.candidates, live_kata);
                self.selected_idx = 0;
                return;
            }
            PreeditOverride::ForceHalfKatakana => {
                self.ends_with_english = false;
                self.is_all_english = false;
                let live_hk = if self.resolve_trailing_n_in_preview {
                    let h = romaji_fallback::romaji_to_hiragana_forced(&self.raw_preedit, true);
                    jpen_segmenter::to_halfwidth_katakana(&h)
                } else {
                    let lower = self.raw_preedit.to_ascii_lowercase();
                    let (_, tail, stable_hira) =
                        jpen_segmenter::split_japanese_pending_tail(&lower);
                    format!(
                        "{}{}",
                        jpen_segmenter::to_halfwidth_katakana(&stable_hira),
                        tail
                    )
                };
                self.display_preedit.clone_from(&live_hk);
                self.candidates.clear();
                push_unique(&mut self.candidates, live_hk);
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
            self.selected_idx = 0;
            return;
        }

        // Classic mode, Esc Hiragana-lock, no reading-guarded dictionary, or `< 2` Japanese morae
        // (`あ`, `きょ`, `えー`, `ん？`): display clean Hiragana + preserved English without Kanji flash!
        if !self.live_conversion
            || self.hiragana_locked
            || self.dict.is_none()
            || seg.japanese_mora_count < 2
        {
            self.display_preedit.clone_from(&seg.mixed_yomi_live);
            self.candidates.clear();
            push_unique(&mut self.candidates, seg.mixed_yomi_live);
            self.selected_idx = 0;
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
            self.candidates.clear();
            push_unique(&mut self.candidates, self.display_preedit.clone());
            self.selected_idx = 0;
            return;
        }

        // Evaluate reading-guarded Live Kanji Conversion on `seg.stable_convert_prefix`
        let live_surface = self.compute_live_surface_for_prefix(&seg);
        self.last_stable_prefix = seg.stable_convert_prefix;
        self.last_stable_surface.clone_from(&live_surface);
        self.display_preedit = format!("{live_surface}{}", seg.pending_romaji_tail);
        self.candidates.clear();
        push_unique(&mut self.candidates, self.display_preedit.clone());
        self.selected_idx = 0;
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
        {
            return ep_text;
        }
        if let Some((ep_text, _)) = self
            .engine
            .lookup_episodic(stable_yomi.as_bytes())
            .into_iter()
            .next()
        {
            return ep_text;
        }

        // 2. Exact-reading OR Consonant-Subsequence Shorthand Mozc Lattice + cached Galois-03a reranking
        let Some(dict) = self.dict.clone() else {
            return stable_yomi.clone();
        };
        let has_english_span = seg
            .spans
            .iter()
            .any(|s| matches!(s, jpen_segmenter::JpEnSpan::English { .. }));
        if seg.has_shorthand && !has_english_span {
            let sh_paths = dict.convert_shorthand_nbest(&self.raw_preedit, MAX_NEURAL_RERANK_PATHS);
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
        let user_spans = self.user_lexicon.reading_spans();
        let lattice_paths =
            dict.convert_nbest_with_user_entries(stable_yomi, nbest_count, &user_spans);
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
            self.candidates.clear();
            self.display_preedit.clear();
            self.selected_idx = 0;
            return;
        }
        let raw = self.raw_preedit.clone();
        let top_k = self.opts.top_k.max(6);
        let mut cands = self.compute_ranked_candidates(&raw, top_k, false);
        // When an explicit per-clause forced override (`F6`..`F10`) was active in `Composing`
        // (and not a persistent global `ForcedInputMode`, where `Space` converts to Kanji on demand),
        // promote the forced surface to #1 so opening the candidate list doesn't discard `F6`/`F7`!
        if self.forced_input_mode == ForcedInputMode::Auto {
            let forced_top = match self.preedit_override {
                PreeditOverride::ForceHiragana => {
                    Some(romaji_fallback::romaji_to_hiragana_forced(&raw, true))
                }
                PreeditOverride::ForceKatakana => {
                    let h = romaji_fallback::romaji_to_hiragana_forced(&raw, true);
                    Some(jpen_segmenter::to_fullwidth_katakana(&h))
                }
                PreeditOverride::ForceHalfKatakana => {
                    let h = romaji_fallback::romaji_to_hiragana_forced(&raw, true);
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
                cands.retain(|x| x != &ft);
                cands.insert(0, ft);
            }
        }
        self.candidates = cands;
        if !self.candidates.is_empty() {
            self.selected_idx = self.selected_idx.min(self.candidates.len() - 1);
        } else {
            self.selected_idx = 0;
        }
    }

    fn commit_to_engine(&mut self, raw_keys: &str, chosen: &str) {
        self.invalidate_caches();
        // Keep ZBT updates inside Galois-03a's in-distribution clause window (`<= 64` bytes).
        if raw_keys.len() <= 64 && chosen.len() <= 128 {
            self.engine.commit_clause(raw_keys.as_bytes(), chosen);
        }
    }

    fn commit_candidate_at(&mut self, idx: usize) -> ImeOutcome {
        if let Some(chosen) = self.candidates.get(idx).cloned() {
            let raw = self.raw_preedit.clone();
            self.commit_to_engine(&raw, &chosen);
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
        let chosen = self
            .candidates
            .get(self.selected_idx)
            .cloned()
            .unwrap_or_else(|| self.resolve_composing_commit_text());
        let raw = self.raw_preedit.clone();
        self.commit_to_engine(&raw, &chosen);
        self.clear_preedit_state();
        chosen
    }

    fn clear_preedit_state(&mut self) {
        self.phase = ImePhase::Idle;
        self.raw_preedit.clear();
        self.display_preedit.clear();
        self.candidates.clear();
        self.selected_idx = 0;
        self.hiragana_locked = false;
        self.resolve_trailing_n_in_preview = false;
        self.preedit_override = PreeditOverride::Auto;
        self.ends_with_english = false;
        self.is_all_english = false;
        self.last_stable_prefix.clear();
        self.last_stable_surface.clear();
        self.last_live_segments.clear();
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
        let yomi = seg.mixed_yomi_convert;
        let full_pure_hira = romaji_fallback::romaji_to_hiragana_for_convert(raw_preedit);
        let kata = romaji_fallback::hiragana_to_katakana(&full_pure_hira);

        let mut deduped: Vec<String> = Vec::with_capacity(top_k + 5);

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

        // 1. User ZBT Episodic Fast Memory exact matches always take top priority!
        for (ep_text, _hits) in self.engine.lookup_episodic(raw_preedit.as_bytes()) {
            push_unique(&mut deduped, ep_text);
        }
        if yomi != raw_preedit {
            for (ep_text, _hits) in self.engine.lookup_episodic(yomi.as_bytes()) {
                push_unique(&mut deduped, ep_text);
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
        if seg.is_all_english {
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
            if !full_pure_hira.chars().any(|c| c.is_ascii_alphabetic()) {
                push_unique(&mut deduped, full_pure_hira);
                push_unique(&mut deduped, kata);
            }
            return deduped;
        }

        // 3. Shorthand / vowel-omission conversion (`anmrsgkhni` -> `あんまりすごくはない`,
        //    `nhng` -> `日本語`, `rgt` -> `ありがとう`, `knnchwa` -> `こんにちは`, `tkyo` -> `東京`):
        //    First runs the exact Mozc consonant-subsequence Viterbi+A* lattice reranked by
        //    `Galois-03a` (zero raw-ASCII consonant leakage), then appends any high-confidence
        //    neural candidates!
        let has_english_span = seg
            .spans
            .iter()
            .any(|s| matches!(s, jpen_segmenter::JpEnSpan::English { .. }));
        let shorthand_mode = !has_english_span
            && (seg.has_shorthand
                || romaji_fallback::is_pure_consonant_skeleton(raw_preedit)
                || romaji_fallback::has_unparsed_lowercase_consonants(raw_preedit, &yomi));

        if shorthand_mode {
            let dict_clone = self.dict.clone();
            if let Some(ref dict) = dict_clone {
                let sh_nbest = (top_k * 2).clamp(MAX_NEURAL_RERANK_PATHS, 10);
                let sh_paths = dict.convert_shorthand_nbest(raw_preedit, sh_nbest);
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
                        push_unique(&mut deduped, text);
                    }
                    // Also include pure Hiragana reading of the top shorthand path!
                    if !top_reading.is_empty() {
                        push_unique(&mut deduped, top_reading);
                    }
                }
            }

            // Only run unconstrained autoregressive beam search if the Mozc shorthand lattice
            // wasn't available or produced `< 2` candidates (keeps latency `< 5 ms` when `.hcdict` is loaded!).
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
            let yomi_chars = yomi.chars().count();
            let nbest_count = if yomi_chars <= 11 && raw_preedit.len() <= 26 {
                (top_k * 2).clamp(MAX_NEURAL_RERANK_PATHS, 10)
            } else {
                3
            };
            let user_spans = self.user_lexicon.reading_spans();
            let lattice_paths =
                dict.convert_nbest_with_user_entries(&yomi, nbest_count, &user_spans);
            if !lattice_paths.is_empty() {
                let reranked = self.rerank_lattice_with_galois(
                    &dict,
                    raw_preedit,
                    &yomi,
                    &lattice_paths,
                    apply_hysteresis,
                );
                for text in reranked {
                    push_unique(&mut deduped, text);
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

        // 5. Deterministic Hiragana (mixed & pure), Katakana, and Raw ASCII fallbacks
        push_unique(&mut deduped, yomi);
        if full_pure_hira != raw_preedit {
            push_unique(&mut deduped, full_pure_hira);
        }
        push_unique(&mut deduped, kata);
        push_unique(&mut deduped, raw_preedit.to_string());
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
            // Pure ASCII chunk (e.g. inline English `"google"`, `"meeting"`) or isolated symbol (`"→"`) needs zero neural scoring!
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

            let user_spans = self.user_lexicon.reading_spans();
            let local_paths = dict.convert_nbest_with_user_entries(c_yomi, 4, &user_spans);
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
        // Keep ASCII/English segments AND standalone symbol boundaries (`→`, `←`, `『`, `…`)
        // isolated in their own chunk so surrounding Japanese clauses score cleanly in pure Hiragana -> Kanji space!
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
    fn ascii_identifier_fallback_is_preserved_and_deduped() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        for ch in "kntw".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().candidates, vec!["kntw".to_string()]);
    }

    #[test]
    fn partial_vowel_omission_live_conversion_and_meltype_forced_modes() {
        // Extended mini dict with `あんまり`, `すごく`, `ない`, `おぺん`/`開け`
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

        // 2. Sticky Forced Kana (`F6` / `Ctrl+J`): locks preedit to Hiragana even across English words
        //    and continues in Hiragana as more keys are typed!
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

        // 3. Sticky Forced English (`F10` / `無変換` / `Ctrl+;`) & Mid-Composition `TogglePreeditLang` (`半角/全角`)
        for ch in "nihon".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        // Flip JP -> EN via mid-composition `半角/全角` (`TogglePreeditLang`)
        session.handle_key(KeyInput::TogglePreeditLang);
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "nihon");
        // Continuing to type in forced ASCII stays raw ASCII!
        session.handle_key(KeyInput::Char('g'));
        session.handle_key(KeyInput::Char('o'));
        assert_eq!(session.view().display_preedit, "nihongo");
        // Flip EN -> JP back via `TogglePreeditLang`!
        session.handle_key(KeyInput::TogglePreeditLang);
        assert_eq!(session.view().display_preedit, "日本語");
        let ImeOutcome::Committed { text: jp_flip, .. } = session.handle_key(KeyInput::Enter)
        else {
            panic!("expected Committed");
        };
        assert_eq!(jp_flip, "日本語");

        // 4. Forced Japanese (`変換` / `ForceJapanese`) overrides auto-English (`main` -> `まいん` / `マイン`)!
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

        // 5. `zh` / `zj` / `zk` / `zl` live-display arrows (`←` / `↓` / `↑` / `→`) and cycle `⇒` on Space!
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

        // 6. Repeated `F10` cycles `as-typed -> UPPER -> Title -> as-typed`, and `CommitAscii` (`F11` / `Shift+F10`)
        //    1-stroke direct-commits as Half-width ASCII and teaches ZBT English!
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

        // 7. Interactive CLI & parent-directory typing (`cd ..`, `../`, `.\packaging\windows\update.cmd`)
        //    auto-recognizes ASCII commands, spaces, and symbols without needing `F10`!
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

        // Typing `.` alone shows `。`, and typing the second `.` immediately flips to `..` (`../`)!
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

        // Simulate an accidental prior commit `kawakami -> 川神`, then explicit `Ctrl`x2 feedback `kawakami -> 川上`.
        session.commit_explicit("kawakami", "川神");
        session.teach_commit("kawakami", "川上");
        assert_eq!(session.convert_once("kawakami", 3)[0], "川上");

        // Teach `garoa -> Galois` and verify BOTH standalone `"garoa"` AND multi-word `"garoanoriron"`!
        session.teach_commit("garoa", "Galois");
        assert_eq!(session.convert_once("garoa", 3)[0], "Galois");
        assert_eq!(session.convert_once("garoanoriron", 3)[0], "Galoisの理論");

        // Verify `restore_preedit` cleanly brings back live composition after `Esc` cancel!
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

        // 1. Pressing F6 / F7 / F8 on trailing 'n' (`nihon`) resolves 'n' -> 'ん'/'ン'/'ﾝ' immediately,
        //    yet typing 'a' afterwards seamlessly forms 'な'/'ナ'/'ﾅ'!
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

        // 2. F6 on all-uppercase `"NIHONGO"` normalizes to `"にほんご"` and stays #1 on `Space`!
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

        // 3. 1-stroke CommitHiragana / CommitKatakana / CommitHalfKatakana / CommitFullAscii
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

        // 4. Persistent global `ForcedInputMode::Hiragana` & `ForcedInputMode::Katakana`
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
        // Pressing Space in persistent mode still lets the user select Kanji on demand!
        session.handle_key(KeyInput::Space);
        assert!(session.view().candidates.contains(&"日本語".to_string()));
        let _ = session.handle_key(KeyInput::Enter);
    }
}
