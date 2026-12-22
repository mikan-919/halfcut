//! Persistent bounded user feedback lexicon (`user_lexicon.tsv`).
//!
//! Stores explicit user corrections taught via the `Ctrl` double-tap inline feedback box
//! so taught words/phrases take immediate top-1 priority both as standalone inputs and
//! as sub-spans inside multi-word Mozc Viterbi/A* lattice conversions.

use std::fs;
use std::path::Path;

use crate::romaji_fallback;

/// Fixed upper bound on stored user feedback entries to preserve O(1) bounded session memory.
pub const MAX_USER_LEXICON_ENTRIES: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserLexEntry {
    pub raw_key: String,
    pub reading_hira: String,
    pub surface: String,
    pub hits: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UserReadingSpan<'a> {
    pub reading: &'a str,
    pub surface: &'a str,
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
        let raw_trimmed = raw_keys.trim();
        let clean_surface: String = surface
            .chars()
            .filter(|&c| c != '\0' && c != '\r' && c != '\n')
            .collect();
        if raw_trimmed.is_empty() || clean_surface.is_empty() {
            return false;
        }

        let raw_key = raw_trimmed.to_ascii_lowercase();
        let hira_candidate = romaji_fallback::romaji_to_hiragana_for_convert(raw_trimmed);
        let reading_hira = if !hira_candidate.is_empty()
            && !hira_candidate.chars().any(|c| c.is_ascii_alphabetic())
        {
            hira_candidate
        } else {
            String::new()
        };

        let mut prev_hits = 0u32;
        if let Some(pos) = self.entries.iter().position(|e| {
            e.surface == clean_surface
                && (e.raw_key == raw_key
                    || (!reading_hira.is_empty() && e.reading_hira == reading_hira))
        }) {
            let removed = self.entries.remove(pos);
            prev_hits = removed.hits;
        }

        self.entries.insert(
            0,
            UserLexEntry {
                raw_key,
                reading_hira,
                surface: clean_surface,
                hits: prev_hits.saturating_add(1),
            },
        );
        if self.entries.len() > MAX_USER_LEXICON_ENTRIES {
            self.entries.truncate(MAX_USER_LEXICON_ENTRIES);
        }
        true
    }

    /// Looks up user-taught surfaces matching `raw_keys` (case-insensitive on ASCII), most-recent first.
    pub fn lookup_by_raw(&self, raw_keys: &str) -> Vec<String> {
        let q = raw_keys.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in &self.entries {
            if e.raw_key == q && !out.contains(&e.surface) {
                out.push(e.surface.clone());
            }
        }
        out
    }

    /// Looks up user-taught surfaces matching pure Hiragana `reading_hira`, most-recent first.
    pub fn lookup_by_reading(&self, reading_hira: &str) -> Vec<String> {
        if reading_hira.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        for e in &self.entries {
            if !e.reading_hira.is_empty()
                && e.reading_hira == reading_hira
                && !out.contains(&e.surface)
            {
                out.push(e.surface.clone());
            }
        }
        out
    }

    /// Returns `(reading_hira, surface)` spans for injection into the Mozc Viterbi/A* lattice.
    pub fn reading_spans(&self) -> Vec<UserReadingSpan<'_>> {
        self.entries
            .iter()
            .filter(|e| !e.reading_hira.is_empty())
            .map(|e| UserReadingSpan {
                reading: e.reading_hira.as_str(),
                surface: e.surface.as_str(),
            })
            .collect()
    }

    pub fn encode_tsv(&self) -> String {
        let mut out = String::from(
            "# halfcut-user-lexicon v1\n\
             # 書式: <ローマ字><TAB><よみ(ひらがな)><TAB><変換後表記><TAB><学習回数>\n\
             # 手動追記は 2列 (<よみ または ローマ字><TAB><変換後表記>) でも認識されます。\n",
        );
        for e in &self.entries {
            out.push_str(&escape_field(&e.raw_key));
            out.push('\t');
            out.push_str(&escape_field(&e.reading_hira));
            out.push('\t');
            out.push_str(&escape_field(&e.surface));
            out.push('\t');
            out.push_str(&e.hits.to_string());
            out.push('\n');
        }
        out
    }

    pub fn decode_tsv(content: &str) -> Self {
        let mut entries = Vec::new();
        for line in content.lines() {
            let trimmed = line.trim_end_matches('\r').trim_start_matches('\u{FEFF}');
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = trimmed.splitn(4, '\t').collect();
            let (raw_key, reading_hira, surface, hits) = match cols.as_slice() {
                [key_or_reading, surf] => {
                    let k = unescape_field(key_or_reading.trim());
                    let s = unescape_field(surf.trim());
                    if k.is_ascii() {
                        let raw_lower = k.to_ascii_lowercase();
                        let hira = romaji_fallback::romaji_to_hiragana_for_convert(&raw_lower);
                        let reading =
                            if !hira.is_empty() && hira.chars().all(|c| !c.is_ascii_alphabetic()) {
                                hira
                            } else {
                                String::new()
                            };
                        (raw_lower, reading, s, 1)
                    } else {
                        (String::new(), k, s, 1)
                    }
                }
                [raw_esc, hira_esc, surf_esc] => (
                    unescape_field(raw_esc),
                    unescape_field(hira_esc),
                    unescape_field(surf_esc),
                    1,
                ),
                [raw_esc, hira_esc, surf_esc, hits_str] => (
                    unescape_field(raw_esc),
                    unescape_field(hira_esc),
                    unescape_field(surf_esc),
                    hits_str.trim().parse::<u32>().ok().unwrap_or(1).max(1),
                ),
                _ => continue,
            };

            if (raw_key.is_empty() && reading_hira.is_empty()) || surface.is_empty() {
                continue;
            }
            entries.push(UserLexEntry {
                raw_key,
                reading_hira,
                surface,
                hits,
            });
            if entries.len() >= MAX_USER_LEXICON_ENTRIES {
                break;
            }
        }
        Self { entries }
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let encoded = self.encode_tsv();
        let tmp_path = path.with_extension("tsv.tmp");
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
        let decoded = UserLexicon::decode_tsv(&tsv);
        assert_eq!(lex, decoded);

        // Manual 2-column user edits (with optional UTF-8 BOM from Windows Notepad) also parse cleanly!
        let manual = "\u{FEFF}# manual entries\nよこはま\t横浜\nhalfcut\tHalfcut\n";
        let manual_lex = UserLexicon::decode_tsv(manual);
        assert_eq!(manual_lex.lookup_by_reading("よこはま"), vec!["横浜"]);
        assert_eq!(manual_lex.lookup_by_raw("halfcut"), vec!["Halfcut"]);
    }
}
