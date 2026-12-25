//! Persistent bounded user dictionary (`user_lexicon.tsv`).
//!
//! Stores user-registered words (with part-of-speech, automatic inflection expansion,
//! suppression entries, and optional comments) plus explicit corrections taught via
//! the `Ctrl` double-tap inline feedback box. Supports MS-IME, Google Japanese Input
//! (Mozc), and Halfcut v1/v2 TSV auto-detected import and export.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::romaji_fallback;

/// Fixed upper bound on stored user dictionary entries to preserve bounded memory.
pub const MAX_USER_LEXICON_ENTRIES: usize = 65_536;

static ATOMIC_SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Part-of-speech tags supported by the Halfcut user dictionary.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum UserPos {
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
    /// Suppresses a matching `(reading_hira, surface)` candidate from lattice conversion.
    Suppression,
}

impl UserPos {
    /// Returns all supported `UserPos` variants in canonical UI order.
    pub const fn all() -> &'static [Self] {
        &[
            Self::Noun,
            Self::ProperNoun,
            Self::SahenNoun,
            Self::VerbGodanKa,
            Self::VerbGodanGa,
            Self::VerbGodanSa,
            Self::VerbGodanTa,
            Self::VerbGodanNa,
            Self::VerbGodanBa,
            Self::VerbGodanMa,
            Self::VerbGodanRa,
            Self::VerbGodanWa,
            Self::VerbIchidan,
            Self::AdjectiveI,
            Self::AdjectiveNa,
            Self::Adverb,
            Self::Suppression,
        ]
    }

    /// Returns the canonical Japanese display/storage label for this part of speech.
    pub const fn as_label(self) -> &'static str {
        match self {
            Self::Noun => "名詞",
            Self::ProperNoun => "固有名詞",
            Self::SahenNoun => "サ変名詞",
            Self::VerbGodanKa => "五段カ行",
            Self::VerbGodanGa => "五段ガ行",
            Self::VerbGodanSa => "五段サ行",
            Self::VerbGodanTa => "五段タ行",
            Self::VerbGodanNa => "五段ナ行",
            Self::VerbGodanBa => "五段バ行",
            Self::VerbGodanMa => "五段マ行",
            Self::VerbGodanRa => "五段ラ行",
            Self::VerbGodanWa => "五段ワ行",
            Self::VerbIchidan => "一段動詞",
            Self::AdjectiveI => "形容詞",
            Self::AdjectiveNa => "形容動詞",
            Self::Adverb => "副詞",
            Self::Suppression => "抑制単語",
        }
    }

    /// Returns the Google Japanese Input (Mozc) TSV label for export.
    pub const fn as_mozc_label(self) -> &'static str {
        match self {
            Self::Noun => "名詞",
            Self::ProperNoun => "固有名詞",
            Self::SahenNoun => "名詞サ変",
            Self::VerbGodanKa => "動詞カ行五段",
            Self::VerbGodanGa => "動詞ガ行五段",
            Self::VerbGodanSa => "動詞サ行五段",
            Self::VerbGodanTa => "動詞タ行五段",
            Self::VerbGodanNa => "動詞ナ行五段",
            Self::VerbGodanBa => "動詞バ行五段",
            Self::VerbGodanMa => "動詞マ行五段",
            Self::VerbGodanRa => "動詞ラ行五段",
            Self::VerbGodanWa => "動詞ワ行五段",
            Self::VerbIchidan => "動詞一段",
            Self::AdjectiveI => "形容詞",
            Self::AdjectiveNa => "名詞形動",
            Self::Adverb => "副詞",
            Self::Suppression => "抑制単語",
        }
    }

    /// Returns the Microsoft IME TSV label for export.
    pub const fn as_msime_label(self) -> &'static str {
        match self {
            Self::Noun => "名詞",
            Self::ProperNoun => "固有名詞",
            Self::SahenNoun => "さ変名詞",
            Self::VerbGodanKa => "カ行五段",
            Self::VerbGodanGa => "ガ行五段",
            Self::VerbGodanSa => "サ行五段",
            Self::VerbGodanTa => "タ行五段",
            Self::VerbGodanNa => "ナ行五段",
            Self::VerbGodanBa => "バ行五段",
            Self::VerbGodanMa => "マ行五段",
            Self::VerbGodanRa => "ラ行五段",
            Self::VerbGodanWa => "ワ行五段",
            Self::VerbIchidan => "一段動詞",
            Self::AdjectiveI => "形容詞",
            Self::AdjectiveNa => "形容動詞",
            Self::Adverb => "副詞",
            Self::Suppression => "抑制単語",
        }
    }

    /// Parses a Halfcut, Mozc (Google Japanese Input), or MS-IME Japanese POS label.
    /// Returns `None` for unrecognized strings so import auto-detection never mistakes
    /// a word surface for a part-of-speech tag.
    pub fn from_label(label: &str) -> Option<Self> {
        let s = label.trim();
        if s.is_empty() {
            return None;
        }
        match s {
            "名詞" | "一般名詞" | "普通名詞" | "短縮よみ" | "顔文字" | "代名詞" | "助数詞"
            | "副詞的名詞" | "記号" | "その他" | "Noun" => Some(Self::Noun),
            "固有名詞" | "人名" | "姓" | "名" | "地名" | "組織" | "社名" | "その他固有名詞"
            | "地名その他" | "名その他" | "名詞,固有名詞" | "ProperNoun" => {
                Some(Self::ProperNoun)
            }
            "サ変名詞" | "さ変名詞" | "名詞サ変" | "サ変" | "名詞,サ変接続" | "SahenNoun" => {
                Some(Self::SahenNoun)
            }
            "五段カ行" | "カ行五段" | "動詞カ行五段" | "五段・カ行" | "カ行五段（促音便）"
            | "カ行五段（イ音便）" | "VerbGodanKa" => Some(Self::VerbGodanKa),
            "五段ガ行" | "ガ行五段" | "動詞ガ行五段" | "五段・ガ行" | "VerbGodanGa" => {
                Some(Self::VerbGodanGa)
            }
            "五段サ行" | "サ行五段" | "動詞サ行五段" | "五段・サ行" | "VerbGodanSa" => {
                Some(Self::VerbGodanSa)
            }
            "五段タ行" | "タ行五段" | "動詞タ行五段" | "五段・タ行" | "VerbGodanTa" => {
                Some(Self::VerbGodanTa)
            }
            "五段ナ行" | "ナ行五段" | "動詞ナ行五段" | "五段・ナ行" | "VerbGodanNa" => {
                Some(Self::VerbGodanNa)
            }
            "五段バ行" | "バ行五段" | "動詞バ行五段" | "五段・バ行" | "VerbGodanBa" => {
                Some(Self::VerbGodanBa)
            }
            "五段マ行" | "マ行五段" | "動詞マ行五段" | "五段・マ行" | "VerbGodanMa" => {
                Some(Self::VerbGodanMa)
            }
            "五段ラ行" | "ラ行五段" | "動詞ラ行五段" | "五段・ラ行" | "VerbGodanRa" => {
                Some(Self::VerbGodanRa)
            }
            "五段ワ行" | "ワ行五段" | "動詞ワ行五段" | "五段・ワ行" | "アワ行五段"
            | "動詞アワ行五段" | "VerbGodanWa" => Some(Self::VerbGodanWa),
            "一段動詞" | "一段" | "動詞一段" | "上一段動詞" | "下一段動詞" | "VerbIchidan" => {
                Some(Self::VerbIchidan)
            }
            "形容詞" | "イ形容詞" | "い形容詞" | "形容詞,自立" | "AdjectiveI" => {
                Some(Self::AdjectiveI)
            }
            "形容動詞" | "名詞形動" | "形動" | "ナ形容詞" | "な形容詞" | "形容動詞語幹"
            | "名詞,形容動詞語幹" | "AdjectiveNa" => Some(Self::AdjectiveNa),
            "副詞" | "接続詞" | "連体詞" | "感動詞" | "あいさつ語" | "Adverb" => {
                Some(Self::Adverb)
            }
            "抑制単語" | "抑制" | "Suppression" => Some(Self::Suppression),
            _ => {
                if s.starts_with("名詞,固有名詞") {
                    Some(Self::ProperNoun)
                } else if s.starts_with("動詞,") {
                    if s.contains("五段・カ行") {
                        Some(Self::VerbGodanKa)
                    } else if s.contains("五段・ガ行") {
                        Some(Self::VerbGodanGa)
                    } else if s.contains("五段・サ行") {
                        Some(Self::VerbGodanSa)
                    } else if s.contains("五段・タ行") {
                        Some(Self::VerbGodanTa)
                    } else if s.contains("五段・ナ行") {
                        Some(Self::VerbGodanNa)
                    } else if s.contains("五段・バ行") {
                        Some(Self::VerbGodanBa)
                    } else if s.contains("五段・マ行") {
                        Some(Self::VerbGodanMa)
                    } else if s.contains("五段・ラ行") {
                        Some(Self::VerbGodanRa)
                    } else if s.contains("五段・ワ行") {
                        Some(Self::VerbGodanWa)
                    } else if s.contains("一段") {
                        Some(Self::VerbIchidan)
                    } else {
                        None
                    }
                } else {
                    None
                }
            }
        }
    }

    pub const fn is_suppression(self) -> bool {
        matches!(self, Self::Suppression)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserLexEntry {
    pub raw_key: String,
    pub reading_hira: String,
    pub surface: String,
    pub pos: UserPos,
    pub comment: String,
    pub hits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserReadingSpan<'a> {
    pub reading: &'a str,
    pub surface: &'a str,
}

/// Conjugation-expanded user dictionary span ready for injection into the Mozc lattice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpandedUserSpan {
    pub reading: String,
    pub surface: String,
    pub pos: UserPos,
    /// Zero-based priority index (0 = highest / most recently added).
    pub priority: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserLexicon {
    entries: Vec<UserLexEntry>,
}

impl UserLexicon {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[UserLexEntry] {
        &self.entries
    }

    /// Records or promotes an explicit `(raw_keys -> surface)` user correction to #1 priority.
    pub fn teach(&mut self, raw_keys: &str, surface: &str) -> bool {
        self.add_entry(raw_keys, "", surface, UserPos::Noun, "")
    }

    /// Adds or promotes a user dictionary entry with explicit POS and optional comment.
    pub fn add_entry(
        &mut self,
        raw_key: &str,
        reading_hira: &str,
        surface: &str,
        pos: UserPos,
        comment: &str,
    ) -> bool {
        let raw_trimmed = raw_key.trim();
        let clean_raw: String = sanitize_field(raw_trimmed).to_ascii_lowercase();
        let clean_surface = sanitize_field(surface);
        let clean_comment = sanitize_field(comment);
        if clean_surface.is_empty() {
            return false;
        }

        let explicit_hira = katakana_to_hiragana(&sanitize_field(reading_hira.trim()));
        let clean_hira = if !explicit_hira.is_empty() {
            explicit_hira
        } else if !clean_raw.is_empty() {
            let hira_candidate = romaji_fallback::romaji_to_hiragana_for_convert(raw_trimmed);
            if !hira_candidate.is_empty()
                && !hira_candidate.chars().any(|c| c.is_ascii_alphabetic())
            {
                hira_candidate
            } else {
                String::new()
            }
        } else {
            String::new()
        };

        if clean_raw.is_empty() && clean_hira.is_empty() {
            return false;
        }

        let mut prev_hits = 0u32;
        if let Some(idx) = self.entries.iter().position(|e| {
            e.surface == clean_surface
                && e.pos == pos
                && ((!clean_raw.is_empty() && e.raw_key == clean_raw)
                    || (!clean_hira.is_empty() && e.reading_hira == clean_hira))
        }) {
            let removed = self.entries.remove(idx);
            prev_hits = removed.hits;
        }

        self.entries.insert(
            0,
            UserLexEntry {
                raw_key: clean_raw,
                reading_hira: clean_hira,
                surface: clean_surface,
                pos,
                comment: clean_comment,
                hits: prev_hits.saturating_add(1),
            },
        );
        if self.entries.len() > MAX_USER_LEXICON_ENTRIES {
            self.entries.truncate(MAX_USER_LEXICON_ENTRIES);
        }
        true
    }

    /// Removes all entries matching `(reading_or_raw, surface)`. Returns `true` if any were removed.
    pub fn remove_entry(&mut self, reading_or_raw: &str, surface: &str) -> bool {
        let q_raw = reading_or_raw.trim().to_ascii_lowercase();
        let q_hira = katakana_to_hiragana(reading_or_raw.trim());
        if (q_raw.is_empty() && q_hira.is_empty()) || surface.is_empty() {
            return false;
        }
        let before = self.entries.len();
        self.entries.retain(|e| {
            if e.surface != surface {
                return true;
            }
            let raw_match = !q_raw.is_empty() && !e.raw_key.is_empty() && e.raw_key == q_raw;
            let hira_match =
                !q_hira.is_empty() && !e.reading_hira.is_empty() && e.reading_hira == q_hira;
            !(raw_match || hira_match)
        });
        self.entries.len() < before
    }

    /// Returns `true` if `(reading_hira, surface)` is registered as a `Suppression` entry.
    pub fn is_suppressed(&self, reading_hira: &str, surface: &str) -> bool {
        if reading_hira.is_empty() || surface.is_empty() {
            return false;
        }
        self.entries.iter().any(|e| {
            e.pos.is_suppression() && e.reading_hira == reading_hira && e.surface == surface
        })
    }

    /// Returns all `(reading_hira, surface)` pairs marked as `Suppression`.
    pub fn suppressed_pairs(&self) -> Vec<(&str, &str)> {
        self.entries
            .iter()
            .filter(|e| e.pos.is_suppression() && !e.reading_hira.is_empty())
            .map(|e| (e.reading_hira.as_str(), e.surface.as_str()))
            .collect()
    }

    /// Looks up non-suppressed user surfaces matching `raw_keys` (case-insensitive ASCII), most-recent first.
    pub fn lookup_by_raw(&self, raw_keys: &str) -> Vec<String> {
        let q = raw_keys.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in &self.entries {
            if !e.pos.is_suppression() && e.raw_key == q && !out.contains(&e.surface) {
                out.push(e.surface.clone());
            }
        }
        out
    }

    /// Looks up non-suppressed user surfaces matching pure Hiragana `reading_hira`, most-recent first.
    pub fn lookup_by_reading(&self, reading_hira: &str) -> Vec<String> {
        if reading_hira.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in &self.entries {
            if !e.pos.is_suppression()
                && !e.reading_hira.is_empty()
                && e.reading_hira == reading_hira
                && !out.contains(&e.surface)
            {
                out.push(e.surface.clone());
            }
        }
        out
    }

    /// Prefix lookup for predictive conversion, returning `(reading, surface, comment)` tuples.
    /// Suppression entries are excluded.
    pub fn lookup_prefix(
        &self,
        raw_prefix: &str,
        hira_prefix: &str,
        max_results: usize,
    ) -> Vec<(String, String, String)> {
        if max_results == 0 {
            return Vec::new();
        }
        let raw_p = raw_prefix.trim().to_ascii_lowercase();
        let hira_p = katakana_to_hiragana(hira_prefix.trim());
        if raw_p.is_empty() && hira_p.is_empty() {
            return Vec::new();
        }

        let mut out = Vec::with_capacity(max_results.min(32));
        for e in &self.entries {
            if e.pos.is_suppression() {
                continue;
            }
            let raw_hit = !raw_p.is_empty() && !e.raw_key.is_empty() && e.raw_key.starts_with(&raw_p);
            let hira_hit = !hira_p.is_empty()
                && !e.reading_hira.is_empty()
                && e.reading_hira.starts_with(&hira_p);
            if !raw_hit && !hira_hit {
                continue;
            }
            let reading = if !e.reading_hira.is_empty() {
                e.reading_hira.as_str()
            } else {
                e.raw_key.as_str()
            };
            if out
                .iter()
                .any(|(r, s, _): &(String, String, String)| r == reading && s == &e.surface)
            {
                continue;
            }
            out.push((reading.to_string(), e.surface.clone(), e.comment.clone()));
            if out.len() >= max_results {
                break;
            }
        }
        out
    }

    /// Returns non-suppressed `(reading_hira, surface)` spans for injection into the Mozc lattice.
    pub fn reading_spans(&self) -> Vec<UserReadingSpan<'_>> {
        self.entries
            .iter()
            .filter(|e| !e.pos.is_suppression() && !e.reading_hira.is_empty())
            .map(|e| UserReadingSpan {
                reading: e.reading_hira.as_str(),
                surface: e.surface.as_str(),
            })
            .collect()
    }

    /// Returns conjugation-expanded non-suppressed spans for `MozcLatticeDict::convert_nbest_extended`
    /// and `convert_shorthand_nbest_with_user`.
    pub fn expanded_spans(&self) -> Vec<ExpandedUserSpan> {
        let mut out = Vec::with_capacity(self.entries.len());
        for (priority, e) in self.entries.iter().enumerate() {
            if e.pos.is_suppression() || e.reading_hira.is_empty() {
                continue;
            }
            match e.pos {
                UserPos::VerbGodanKa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "く", &["か", "き", "く", "け", "こ", "い"]);
                }
                UserPos::VerbGodanGa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "ぐ", &["が", "ぎ", "ぐ", "げ", "ご", "い"]);
                }
                UserPos::VerbGodanSa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "す", &["さ", "し", "す", "せ", "そ"]);
                }
                UserPos::VerbGodanTa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "つ", &["た", "ち", "つ", "て", "と", "っ"]);
                }
                UserPos::VerbGodanNa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "ぬ", &["な", "に", "ぬ", "ね", "の", "ん"]);
                }
                UserPos::VerbGodanBa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "ぶ", &["ば", "び", "ぶ", "べ", "ぼ", "ん"]);
                }
                UserPos::VerbGodanMa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "む", &["ま", "み", "む", "め", "も", "ん"]);
                }
                UserPos::VerbGodanRa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "る", &["ら", "り", "る", "れ", "ろ", "っ"]);
                }
                UserPos::VerbGodanWa => {
                    expand_with_stem(&mut out, &e.reading_hira, &e.surface, e.pos, priority, "う", &["わ", "い", "う", "え", "お", "っ"]);
                }
                UserPos::VerbIchidan => {
                    expand_with_stem(
                        &mut out,
                        &e.reading_hira,
                        &e.surface,
                        e.pos,
                        priority,
                        "る",
                        &["", "る", "た", "て", "な", "よ", "れ", "ろ"],
                    );
                }
                UserPos::AdjectiveI => {
                    expand_with_stem(
                        &mut out,
                        &e.reading_hira,
                        &e.surface,
                        e.pos,
                        priority,
                        "い",
                        &["", "い", "く", "か", "け", "かっ", "かろ", "けれ", "さ"],
                    );
                }
                UserPos::Noun
                | UserPos::ProperNoun
                | UserPos::SahenNoun
                | UserPos::AdjectiveNa
                | UserPos::Adverb => {
                    out.push(ExpandedUserSpan {
                        reading: e.reading_hira.clone(),
                        surface: e.surface.clone(),
                        pos: e.pos,
                        priority,
                    });
                }
                UserPos::Suppression => {}
            }
        }
        out
    }

    /// Encodes the lexicon in Halfcut v2 TSV format (6 columns).
    pub fn encode_tsv(&self) -> String {
        let mut out = String::from(
            "# halfcut-user-lexicon v2\n\
             # 書式: <ローマ字><TAB><よみ(ひらがな)><TAB><変換後表記><TAB><品詞><TAB><コメント><TAB><学習回数>\n\
             # MS-IME / Google日本語入力 (Mozc) 形式や 2列 (<よみ または ローマ字><TAB><表記>) も自動判別で読み込めます。\n",
        );
        for e in &self.entries {
            out.push_str(&escape_field(&e.raw_key));
            out.push('\t');
            out.push_str(&escape_field(&e.reading_hira));
            out.push('\t');
            out.push_str(&escape_field(&e.surface));
            out.push('\t');
            out.push_str(e.pos.as_label());
            out.push('\t');
            out.push_str(&escape_field(&e.comment));
            out.push('\t');
            out.push_str(&e.hits.to_string());
            out.push('\n');
        }
        out
    }

    /// Exports the lexicon in `"mozc"`, `"msime"`, or `"halfcut"` (default) format.
    pub fn export_format(&self, format: &str) -> String {
        match format.trim().to_ascii_lowercase().as_str() {
            "mozc" | "google" => {
                let mut out = String::new();
                for e in &self.entries {
                    let reading = if !e.reading_hira.is_empty() {
                        e.reading_hira.as_str()
                    } else {
                        e.raw_key.as_str()
                    };
                    out.push_str(&escape_field(reading));
                    out.push('\t');
                    out.push_str(&escape_field(&e.surface));
                    out.push('\t');
                    out.push_str(e.pos.as_mozc_label());
                    out.push('\t');
                    out.push_str(&escape_field(&e.comment));
                    out.push('\n');
                }
                out
            }
            "msime" | "ms-ime" | "ime" => {
                let mut out = String::from("!Microsoft IME Dictionary Tool\n");
                for e in &self.entries {
                    let reading = if !e.reading_hira.is_empty() {
                        e.reading_hira.as_str()
                    } else {
                        e.raw_key.as_str()
                    };
                    out.push_str(&escape_field(reading));
                    out.push('\t');
                    out.push_str(&escape_field(&e.surface));
                    out.push('\t');
                    out.push_str(e.pos.as_msime_label());
                    out.push('\t');
                    out.push_str(&escape_field(&e.comment));
                    out.push('\n');
                }
                out
            }
            _ => self.encode_tsv(),
        }
    }

    /// Imports entries from MS-IME, Google Japanese Input (Mozc), or Halfcut v1/v2 TSV text.
    /// Automatically skips UTF-8 BOM, `!` MS-IME headers, and `#` comment lines.
    /// Returns the number of entries successfully imported.
    pub fn import_text(&mut self, content: &str) -> usize {
        let mut count = 0usize;
        for line in content.lines() {
            let Some(entry) = parse_lexicon_line(line) else {
                continue;
            };
            if self.add_imported_entry(entry) {
                count += 1;
            }
        }
        count
    }

    fn add_imported_entry(&mut self, entry: UserLexEntry) -> bool {
        if (entry.raw_key.is_empty() && entry.reading_hira.is_empty()) || entry.surface.is_empty() {
            return false;
        }
        let mut prev_hits = 0u32;
        if let Some(idx) = self.entries.iter().position(|e| {
            e.surface == entry.surface
                && e.pos == entry.pos
                && ((!entry.raw_key.is_empty() && e.raw_key == entry.raw_key)
                    || (!entry.reading_hira.is_empty() && e.reading_hira == entry.reading_hira))
        }) {
            prev_hits = self.entries.remove(idx).hits;
        }
        let hits = entry.hits.max(prev_hits).max(1);
        self.entries.insert(
            0,
            UserLexEntry {
                raw_key: entry.raw_key,
                reading_hira: entry.reading_hira,
                surface: entry.surface,
                pos: entry.pos,
                comment: entry.comment,
                hits,
            },
        );
        if self.entries.len() > MAX_USER_LEXICON_ENTRIES {
            self.entries.truncate(MAX_USER_LEXICON_ENTRIES);
        }
        true
    }

    /// Decodes a TSV file preserving entry order and hit counts (supports v2, v1, MS-IME/Mozc, and 2-column).
    pub fn decode_tsv(content: &str) -> Self {
        let mut entries = Vec::new();
        for line in content.lines() {
            let Some(entry) = parse_lexicon_line(line) else {
                continue;
            };
            entries.push(entry);
            if entries.len() >= MAX_USER_LEXICON_ENTRIES {
                break;
            }
        }
        Self { entries }
    }

    /// Atomically saves the lexicon using a PID + sequence-numbered temporary file.
    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let encoded = self.encode_tsv();
        let pid = std::process::id();
        let seq = ATOMIC_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let base_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("user_lexicon.tsv");
        let tmp_path = path.with_file_name(format!("{base_name}.tmp.{pid}.{seq}"));
        if fs::write(&tmp_path, encoded.as_bytes()).is_ok() {
            if fs::rename(&tmp_path, path).is_ok() {
                return Ok(());
            }
            let _ = fs::remove_file(&tmp_path);
        }
        fs::write(path, encoded.as_bytes()).map_err(|e| e.to_string())
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
        Ok(Self::decode_tsv(&content))
    }
}

fn expand_with_stem(
    out: &mut Vec<ExpandedUserSpan>,
    reading_hira: &str,
    surface: &str,
    pos: UserPos,
    priority: usize,
    dict_ending: &str,
    endings: &[&str],
) {
    let (r_stem, s_stem) = match (
        reading_hira.strip_suffix(dict_ending),
        surface.strip_suffix(dict_ending),
    ) {
        (Some(rs), Some(ss)) if !rs.is_empty() && !ss.is_empty() => (rs, ss),
        _ => (reading_hira, surface),
    };
    for &end in endings {
        let mut r = String::with_capacity(r_stem.len() + end.len());
        r.push_str(r_stem);
        r.push_str(end);
        let mut s = String::with_capacity(s_stem.len() + end.len());
        s.push_str(s_stem);
        s.push_str(end);
        if !r.is_empty() && !s.is_empty() {
            out.push(ExpandedUserSpan {
                reading: r,
                surface: s,
                pos,
                priority,
            });
        }
    }
}

fn parse_lexicon_line(line: &str) -> Option<UserLexEntry> {
    let trimmed = line.trim_end_matches('\r').trim_start_matches('\u{FEFF}');
    if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
        return None;
    }

    let cols: Vec<&str> = trimmed.splitn(6, '\t').collect();
    let entry = match cols.as_slice() {
        // Halfcut v2: <raw>\t<hira>\t<surface>\t<pos>\t<comment>\t<hits>
        [raw_esc, hira_esc, surf_esc, pos_str, comment_esc, hits_str] => {
            let raw_key = sanitize_field(&unescape_field(raw_esc)).to_ascii_lowercase();
            let reading_hira = katakana_to_hiragana(&sanitize_field(&unescape_field(hira_esc)));
            let surface = sanitize_field(&unescape_field(surf_esc));
            let pos = UserPos::from_label(pos_str).unwrap_or(UserPos::Noun);
            let comment = sanitize_field(&unescape_field(comment_esc));
            let hits = hits_str.trim().parse::<u32>().ok().unwrap_or(1).max(1);
            UserLexEntry {
                raw_key,
                reading_hira,
                surface,
                pos,
                comment,
                hits,
            }
        }
        // Halfcut v2 without trailing hits: <raw>\t<hira>\t<surface>\t<pos>\t<comment>
        [raw_esc, hira_esc, surf_esc, pos_str, comment_esc] => {
            let pos = UserPos::from_label(pos_str)?;
            let raw_key = sanitize_field(&unescape_field(raw_esc)).to_ascii_lowercase();
            let reading_hira = katakana_to_hiragana(&sanitize_field(&unescape_field(hira_esc)));
            let surface = sanitize_field(&unescape_field(surf_esc));
            let comment = sanitize_field(&unescape_field(comment_esc));
            UserLexEntry {
                raw_key,
                reading_hira,
                surface,
                pos,
                comment,
                hits: 1,
            }
        }
        // 4 columns: either MS-IME/Mozc (<yomi>\t<surface>\t<pos>\t<comment>)
        // or Halfcut v1 (<raw>\t<hira>\t<surface>\t<hits>).
        [c0, c1, c2, c3] => {
            let c3_is_hits = c3.trim().parse::<u32>().is_ok();
            let c2_pos = UserPos::from_label(c2);
            if let Some(pos) = c2_pos
                && (!c3_is_hits || !c0.trim().is_ascii())
            {
                parse_external_entry(c0, c1, pos, c3)
            } else {
                UserLexEntry {
                    raw_key: sanitize_field(&unescape_field(c0)).to_ascii_lowercase(),
                    reading_hira: katakana_to_hiragana(&sanitize_field(&unescape_field(c1))),
                    surface: sanitize_field(&unescape_field(c2)),
                    pos: UserPos::Noun,
                    comment: String::new(),
                    hits: c3.trim().parse::<u32>().ok().unwrap_or(1).max(1),
                }
            }
        }
        // 3 columns: either MS-IME/Mozc (<yomi>\t<surface>\t<pos>)
        // or Halfcut v1 (<raw>\t<hira>\t<surface>).
        [c0, c1, c2] => {
            let c2_pos = UserPos::from_label(c2);
            let looks_like_halfcut_v1_literal_pos = c0.trim().is_ascii()
                && !c0.trim().is_empty()
                && !c1.trim().is_empty()
                && is_pure_kana(c1.trim())
                && c1.trim() != c2.trim();
            if let Some(pos) = c2_pos
                && !looks_like_halfcut_v1_literal_pos
            {
                parse_external_entry(c0, c1, pos, "")
            } else {
                UserLexEntry {
                    raw_key: sanitize_field(&unescape_field(c0)).to_ascii_lowercase(),
                    reading_hira: katakana_to_hiragana(&sanitize_field(&unescape_field(c1))),
                    surface: sanitize_field(&unescape_field(c2)),
                    pos: UserPos::Noun,
                    comment: String::new(),
                    hits: 1,
                }
            }
        }
        // Manual 2-column format: <yomi or romaji>\t<surface>
        [key_or_reading, surf] => {
            let k = sanitize_field(&unescape_field(key_or_reading.trim()));
            let s = sanitize_field(&unescape_field(surf.trim()));
            let (raw_key, reading_hira) = split_key_and_reading(&k);
            UserLexEntry {
                raw_key,
                reading_hira,
                surface: s,
                pos: UserPos::Noun,
                comment: String::new(),
                hits: 1,
            }
        }
        _ => return None,
    };

    if (entry.raw_key.is_empty() && entry.reading_hira.is_empty()) || entry.surface.is_empty() {
        return None;
    }
    Some(entry)
}

fn parse_external_entry(
    reading_raw: &str,
    surface_raw: &str,
    pos: UserPos,
    comment_raw: &str,
) -> UserLexEntry {
    let reading_clean = sanitize_field(&unescape_field(reading_raw.trim()));
    let surface = sanitize_field(&unescape_field(surface_raw.trim()));
    let comment = sanitize_field(&unescape_field(comment_raw.trim()));
    let (raw_key, reading_hira) = split_key_and_reading(&reading_clean);
    UserLexEntry {
        raw_key,
        reading_hira,
        surface,
        pos,
        comment,
        hits: 1,
    }
}

fn split_key_and_reading(k: &str) -> (String, String) {
    if k.is_ascii() {
        let raw_lower = k.to_ascii_lowercase();
        let hira = romaji_fallback::romaji_to_hiragana_for_convert(&raw_lower);
        let reading = if !hira.is_empty() && hira.chars().all(|c| !c.is_ascii_alphabetic()) {
            hira
        } else {
            String::new()
        };
        (raw_lower, reading)
    } else {
        (String::new(), katakana_to_hiragana(k))
    }
}

fn sanitize_field(s: &str) -> String {
    s.chars()
        .filter(|&c| c != '\0' && c != '\r' && c != '\n')
        .collect()
}

fn katakana_to_hiragana(s: &str) -> String {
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

fn is_pure_kana(s: &str) -> bool {
    !s.is_empty()
        && s.chars().all(|c| {
            let cp = c as u32;
            (0x3040..=0x309F).contains(&cp) || (0x30A0..=0x30FF).contains(&cp) || c == 'ー'
        })
}

fn escape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            other => out.push(other),
        }
    }
    out
}

fn unescape_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('\\') => out.push('\\'),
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
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn teach_promotes_latest_correction_and_roundtrips_tsv() {
        let mut lex = UserLexicon::new();
        assert!(lex.teach("kawakami", "川神"));
        assert!(lex.teach("kawakami", "川上"));
        assert!(lex.teach("garoa", "Galois"));

        assert_eq!(lex.lookup_by_raw("kawakami"), vec!["川上", "川神"]);
        assert_eq!(lex.lookup_by_reading("かわかみ"), vec!["川上", "川神"]);
        assert_eq!(lex.lookup_by_reading("がろあ"), vec!["Galois"]);

        let tsv = lex.encode_tsv();
        assert!(tsv.starts_with("# halfcut-user-lexicon v2\n"));
        let decoded = UserLexicon::decode_tsv(&tsv);
        assert_eq!(lex, decoded);

        // Manual 2-column user edits (with optional UTF-8 BOM from Windows Notepad) also parse cleanly!
        let manual = "\u{FEFF}# manual entries\nよこはま\t横浜\nhalfcut\tHalfcut\n";
        let manual_lex = UserLexicon::decode_tsv(manual);
        assert_eq!(manual_lex.lookup_by_reading("よこはま"), vec!["横浜"]);
        assert_eq!(manual_lex.lookup_by_raw("halfcut"), vec!["Halfcut"]);
    }

    #[test]
    fn pos_label_roundtrip_covers_all_variants() {
        for &pos in UserPos::all() {
            assert_eq!(UserPos::from_label(pos.as_label()), Some(pos));
            assert_eq!(UserPos::from_label(pos.as_mozc_label()), Some(pos));
            assert_eq!(UserPos::from_label(pos.as_msime_label()), Some(pos));
        }
        assert_eq!(UserPos::from_label("横浜"), None);
        assert_eq!(UserPos::from_label("Galois"), None);
        assert_eq!(UserPos::from_label(""), None);
    }

    #[test]
    fn expanded_spans_conjugates_godan_ichidan_and_adjective_i() {
        let mut lex = UserLexicon::new();
        assert!(lex.add_entry("gugu", "ぐぐ", "ググ", UserPos::VerbGodanRa, "検索する"));
        assert!(lex.add_entry("tabe", "たべ", "食べ", UserPos::VerbIchidan, ""));
        assert!(lex.add_entry("emo", "えも", "エモ", UserPos::AdjectiveI, "若者言葉"));
        assert!(lex.add_entry("kaku", "かく", "描く", UserPos::VerbGodanKa, ""));
        assert!(lex.add_entry("bad", "ばっど", "悪語", UserPos::Suppression, ""));

        let spans = lex.expanded_spans();
        let has = |r: &str, s: &str| spans.iter().any(|x| x.reading == r && x.surface == s);

        // Godan Ra (stem input)
        for end in ["ら", "り", "る", "れ", "ろ", "っ"] {
            assert!(has(&format!("ぐぐ{end}"), &format!("ググ{end}")), "missing ググ{end}");
        }
        // Godan Ka (dictionary form input -> stem stripped automatically)
        for end in ["か", "き", "く", "け", "こ", "い"] {
            assert!(has(&format!("か{end}"), &format!("描{end}")), "missing 描{end}");
        }
        // Ichidan
        for end in ["", "る", "た", "て", "な", "よ", "れ"] {
            assert!(has(&format!("たべ{end}"), &format!("食べ{end}")), "missing 食べ{end}");
        }
        // Adjective I
        for end in ["い", "く", "か", "け"] {
            assert!(has(&format!("えも{end}"), &format!("エモ{end}")), "missing エモ{end}");
        }
        // Suppression must not appear in expanded spans
        assert!(!has("ばっど", "悪語"));
        assert!(lex.is_suppressed("ばっど", "悪語"));
        assert_eq!(lex.suppressed_pairs(), vec![("ばっど", "悪語")]);
    }

    #[test]
    fn import_msime_mozc_halfcut_v1_v2_and_export_roundtrip() {
        let mut lex = UserLexicon::new();
        let msime_input = "\u{FEFF}!Microsoft IME Dictionary Tool\n\
            !Version: 1\n\
            # comment line\n\
            ぐぐる\tググる\tラ行五段\t検索する\n\
            やまだ\t山田\t固有名詞\t\n\
            へんかん\t変換ミス\t抑制単語\t\n\
            さへん\tデバッグ\t名詞サ変\n\
            kawakami\tかわかみ\t川上\t5\n\
            api\tAPI\t名詞\n";

        let imported = lex.import_text(msime_input);
        assert_eq!(imported, 6);

        // Must never mistake POS label for surface!
        assert_eq!(lex.lookup_by_reading("ぐぐる"), vec!["ググる"]);
        assert_eq!(lex.lookup_by_reading("やまだ"), vec!["山田"]);
        assert_eq!(lex.lookup_by_reading("さへん"), vec!["デバッグ"]);
        assert_eq!(lex.lookup_by_reading("かわかみ"), vec!["川上"]);
        assert_eq!(lex.lookup_by_raw("api"), vec!["API"]);
        assert!(lex.is_suppressed("へんかん", "変換ミス"));
        assert!(lex.lookup_by_reading("へんかん").is_empty());

        // Check exported Mozc & MS-IME formats re-import cleanly
        let mozc_txt = lex.export_format("mozc");
        let mut re_mozc = UserLexicon::new();
        assert_eq!(re_mozc.import_text(&mozc_txt), 6);
        assert!(re_mozc.is_suppressed("へんかん", "変換ミス"));

        let msime_txt = lex.export_format("msime");
        assert!(msime_txt.starts_with("!Microsoft IME Dictionary Tool\n"));
        let mut re_msime = UserLexicon::new();
        assert_eq!(re_msime.import_text(&msime_txt), 6);
        assert_eq!(re_msime.lookup_by_reading("やまだ"), vec!["山田"]);

        let halfcut_txt = lex.export_format("halfcut");
        let re_hc = UserLexicon::decode_tsv(&halfcut_txt);
        assert_eq!(lex, re_hc);
    }

    #[test]
    fn prefix_lookup_and_remove_entry_work_and_skip_suppressions() {
        let mut lex = UserLexicon::new();
        assert!(lex.add_entry("otsukare", "おつかれ", "お疲れ様", UserPos::Noun, "挨拶"));
        assert!(lex.add_entry("otsukai", "おつかい", "お使い", UserPos::Noun, ""));
        assert!(lex.add_entry("otsuru", "おつる", "お鶴", UserPos::Suppression, ""));

        let hits = lex.lookup_prefix("otsu", "おつ", 10);
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().any(|(r, s, c)| r == "おつかれ" && s == "お疲れ様" && c == "挨拶"));
        assert!(hits.iter().any(|(r, s, _)| r == "おつかい" && s == "お使い"));

        assert!(lex.remove_entry("おつかれ", "お疲れ様"));
        assert!(!lex.remove_entry("おつかれ", "お疲れ様"));
        assert_eq!(lex.lookup_prefix("", "おつ", 10).len(), 1);
    }

    #[test]
    fn atomic_save_and_load_roundtrip() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("halfcut_user_lex_test_{}.tsv", std::process::id()));
        let mut lex = UserLexicon::new();
        lex.add_entry("neko", "ねこ", "猫", UserPos::Noun, "動物");
        lex.add_entry("ng", "えぬじー", "NG語", UserPos::Suppression, "");
        lex.save_to_file(&path).expect("save");
        let loaded = UserLexicon::load_from_file(&path).expect("load");
        let _ = fs::remove_file(&path);
        assert_eq!(lex, loaded);
    }
}
