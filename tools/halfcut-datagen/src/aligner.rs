#![forbid(unsafe_code)]

//! Reading aligner converting clauses into sequences of ASCII pass-through runs
//! and aligned Kana readings (via longest-prefix trie matching).

use crate::dict::ReadingTrie;
use crate::romaji::{is_kana, is_kanji, to_hiragana};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlignedSegment {
    /// Inline ASCII / English / code / symbol run passed through verbatim (with optional typo noise).
    Ascii(String),
    /// Japanese Kana or Dictionary-aligned Kanji/compound mapped to its Hiragana reading.
    KanaReading { surface: String, kana: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlignConfig {
    /// When `true` (default), reject any clause containing a Kanji character not covered
    /// by the dictionary trie so zero bogus/missing reading pairs are ever emitted.
    pub strict_kanji: bool,
}

impl Default for AlignConfig {
    fn default() -> Self {
        Self { strict_kanji: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlignedClause {
    pub surface: String,
    pub segments: Vec<AlignedSegment>,
    pub had_unknown_kanji: bool,
}

#[derive(Debug)]
pub struct ReadingAligner {
    trie: ReadingTrie,
    config: AlignConfig,
}

impl ReadingAligner {
    pub fn new(trie: ReadingTrie, config: AlignConfig) -> Self {
        Self { trie, config }
    }

    pub fn with_builtin(config: AlignConfig) -> Self {
        Self::new(ReadingTrie::with_builtin(), config)
    }

    pub fn trie(&self) -> &ReadingTrie {
        &self.trie
    }

    pub fn trie_mut(&mut self) -> &mut ReadingTrie {
        &mut self.trie
    }

    pub fn config(&self) -> AlignConfig {
        self.config
    }

    /// Aligns a raw clause string into ASCII and Kana-reading segments.
    ///
    /// Returns `None` if `strict_kanji` is enabled and any Kanji could not be aligned,
    /// or if the clause produces no segments.
    pub fn align_clause(&self, clause: &str) -> Option<AlignedClause> {
        let chars: Vec<char> = clause.chars().collect();
        if chars.is_empty() {
            return None;
        }

        let mut segments: Vec<AlignedSegment> = Vec::new();
        let mut had_unknown_kanji = false;
        let mut i = 0;

        while i < chars.len() {
            let c = chars[i];

            // 1. Try longest-prefix dictionary match when at a Kanji or compound start.
            if is_kanji(c) {
                if let Some((match_len, reading)) = self.trie.longest_match(&chars, i) {
                    let surface: String = chars[i..i + match_len].iter().collect();
                    segments.push(AlignedSegment::KanaReading {
                        surface,
                        kana: reading.to_string(),
                    });
                    i += match_len;
                    continue;
                } else {
                    had_unknown_kanji = true;
                    if self.config.strict_kanji {
                        return None;
                    }
                    // Non-strict fallback: skip emitting bogus reading, pass character as raw literal.
                    push_ascii(&mut segments, c);
                    i += 1;
                    continue;
                }
            }

            // 2. Kana run (Hiragana / Katakana / ー).
            if is_kana(c) {
                let start = i;
                while i < chars.len() && is_kana(chars[i]) {
                    i += 1;
                }
                let surface: String = chars[start..i].iter().collect();
                let kana = to_hiragana(&surface);
                segments.push(AlignedSegment::KanaReading { surface, kana });
                continue;
            }

            // 3. ASCII or other non-CJK punctuation/symbol run.
            if c.is_ascii() {
                let start = i;
                while i < chars.len() && chars[i].is_ascii() {
                    i += 1;
                }
                let s: String = chars[start..i].iter().collect();
                segments.push(AlignedSegment::Ascii(s));
                continue;
            }

            // 4. Other Unicode (e.g. fullwidth space, symbols, emojis) passed through verbatim.
            push_ascii(&mut segments, c);
            i += 1;
        }

        if segments.is_empty() {
            return None;
        }

        Some(AlignedClause {
            surface: clause.to_string(),
            segments,
            had_unknown_kanji,
        })
    }

    /// Builds an `AlignedClause` directly from a pre-annotated `(surface, reading)` TSV pair.
    pub fn from_tsv_pair(&self, surface: &str, reading: &str) -> Option<AlignedClause> {
        let surface = surface.trim();
        let reading = reading.trim();
        if surface.is_empty() || reading.is_empty() {
            return None;
        }
        let kana = to_hiragana(reading);
        Some(AlignedClause {
            surface: surface.to_string(),
            segments: vec![AlignedSegment::KanaReading {
                surface: surface.to_string(),
                kana,
            }],
            had_unknown_kanji: false,
        })
    }
}

fn push_ascii(segments: &mut Vec<AlignedSegment>, c: char) {
    if let Some(AlignedSegment::Ascii(last)) = segments.last_mut() {
        last.push(c);
    } else {
        segments.push(AlignedSegment::Ascii(c.to_string()));
    }
}
