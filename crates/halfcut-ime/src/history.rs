//! Persistent LRU + frequency-weighted selection history (`user_history.tsv`).
//!
//! Records user-committed `(raw_key, reading_hira -> surface)` selections so recently
//! and frequently chosen conversions float to the top and feed predictive completions.
//! Supports individual deletion (`Ctrl+Delete`), full clear, and atomic TSV persistence.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Maximum number of retained history entries before LRU + frequency eviction kicks in.
pub const MAX_HISTORY_ENTRIES: usize = 4096;

static HISTORY_SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub reading_hira: String,
    pub raw_key: String,
    pub surface: String,
    pub count: u32,
    pub last_seq: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UserHistory {
    entries: Vec<HistoryEntry>,
    next_seq: u64,
}

impl UserHistory {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_seq: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// Records a committed conversion selection, updating its frequency count and recency sequence.
    pub fn record(&mut self, raw_key: &str, reading_hira: &str, surface: &str) {
        let clean_raw = sanitize_field(raw_key.trim()).to_ascii_lowercase();
        let clean_hira = katakana_to_hiragana(&sanitize_field(reading_hira.trim()));
        let clean_surface = sanitize_field(surface);
        if clean_surface.is_empty() || (clean_raw.is_empty() && clean_hira.is_empty()) {
            return;
        }

        self.next_seq = self.next_seq.saturating_add(1);
        let seq = self.next_seq;

        if let Some(existing) = self.entries.iter_mut().find(|e| {
            e.surface == clean_surface
                && ((!clean_hira.is_empty() && e.reading_hira == clean_hira)
                    || (!clean_raw.is_empty() && e.raw_key == clean_raw))
        }) {
            existing.count = existing.count.saturating_add(1);
            existing.last_seq = seq;
            if existing.raw_key.is_empty() && !clean_raw.is_empty() {
                existing.raw_key = clean_raw;
            }
            if existing.reading_hira.is_empty() && !clean_hira.is_empty() {
                existing.reading_hira = clean_hira;
            }
            return;
        }

        if self.entries.len() >= MAX_HISTORY_ENTRIES {
            self.evict_one();
        }
        self.entries.push(HistoryEntry {
            reading_hira: clean_hira,
            raw_key: clean_raw,
            surface: clean_surface,
            count: 1,
            last_seq: seq,
        });
    }

    /// Deletes history entries matching `(reading_or_raw, surface)` (e.g. via `Ctrl+Delete`).
    /// Returns `true` if at least one entry was removed.
    pub fn delete(&mut self, reading_or_raw: &str, surface: &str) -> bool {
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
            let raw_hit = !q_raw.is_empty() && !e.raw_key.is_empty() && e.raw_key == q_raw;
            let hira_hit =
                !q_hira.is_empty() && !e.reading_hira.is_empty() && e.reading_hira == q_hira;
            !(raw_hit || hira_hit)
        });
        self.entries.len() < before
    }

    /// Returns committed surfaces matching exact `reading_hira`, ordered by frequency + recency.
    pub fn lookup_exact(&self, reading_hira: &str, max_results: usize) -> Vec<String> {
        if reading_hira.is_empty() || max_results == 0 {
            return Vec::new();
        }
        let q = katakana_to_hiragana(reading_hira);
        let mut matches: Vec<(i64, u64, &str)> = self
            .entries
            .iter()
            .filter(|e| !e.reading_hira.is_empty() && e.reading_hira == q)
            .map(|e| (self.ranking_score(e), e.last_seq, e.surface.as_str()))
            .collect();
        matches.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        let mut out = Vec::with_capacity(max_results.min(matches.len()));
        for (_, _, surface) in matches {
            if !out.iter().any(|s: &String| s == surface) {
                out.push(surface.to_string());
                if out.len() >= max_results {
                    break;
                }
            }
        }
        out
    }

    /// Returns `(reading, surface)` prefix predictions matching `raw_prefix` or `hira_prefix`,
    /// ordered by frequency + recency.
    pub fn lookup_prefix(
        &self,
        raw_prefix: &str,
        hira_prefix: &str,
        max_results: usize,
    ) -> Vec<(String, String)> {
        if max_results == 0 {
            return Vec::new();
        }
        let raw_p = raw_prefix.trim().to_ascii_lowercase();
        let hira_p = katakana_to_hiragana(hira_prefix.trim());
        if raw_p.is_empty() && hira_p.is_empty() {
            return Vec::new();
        }

        let mut matches: Vec<(i64, u64, &HistoryEntry)> = self
            .entries
            .iter()
            .filter(|e| {
                let raw_hit =
                    !raw_p.is_empty() && !e.raw_key.is_empty() && e.raw_key.starts_with(&raw_p);
                let hira_hit = !hira_p.is_empty()
                    && !e.reading_hira.is_empty()
                    && e.reading_hira.starts_with(&hira_p);
                raw_hit || hira_hit
            })
            .map(|e| (self.ranking_score(e), e.last_seq, e))
            .collect();
        matches.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

        let mut out = Vec::with_capacity(max_results.min(matches.len()));
        for (_, _, entry) in matches {
            if out.iter().any(|(_, s): &(String, String)| s == &entry.surface) {
                continue;
            }
            let reading = if !entry.reading_hira.is_empty() {
                entry.reading_hira.clone()
            } else {
                entry.raw_key.clone()
            };
            out.push((reading, entry.surface.clone()));
            if out.len() >= max_results {
                break;
            }
        }
        out
    }

    /// Removes all history entries and resets the sequence counter.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.next_seq = 0;
    }

    /// Encodes the history in TSV format (`user_history.tsv`).
    pub fn encode_tsv(&self) -> String {
        let mut out = String::from(
            "# halfcut-user-history v1\n\
             # 書式: <ローマ字><TAB><よみ(ひらがな)><TAB><確定表記><TAB><回数><TAB><最終シーケンス>\n",
        );
        for e in &self.entries {
            out.push_str(&escape_field(&e.raw_key));
            out.push('\t');
            out.push_str(&escape_field(&e.reading_hira));
            out.push('\t');
            out.push_str(&escape_field(&e.surface));
            out.push('\t');
            out.push_str(&e.count.to_string());
            out.push('\t');
            out.push_str(&e.last_seq.to_string());
            out.push('\n');
        }
        out
    }

    /// Decodes a `user_history.tsv` string.
    pub fn decode_tsv(content: &str) -> Self {
        let mut entries = Vec::new();
        let mut max_seq = 0u64;
        for line in content.lines() {
            let trimmed = line.trim_end_matches('\r').trim_start_matches('\u{FEFF}');
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = trimmed.splitn(5, '\t').collect();
            let [raw_esc, hira_esc, surf_esc, count_str, seq_str] = cols.as_slice() else {
                continue;
            };
            let raw_key = sanitize_field(&unescape_field(raw_esc)).to_ascii_lowercase();
            let reading_hira = katakana_to_hiragana(&sanitize_field(&unescape_field(hira_esc)));
            let surface = sanitize_field(&unescape_field(surf_esc));
            if surface.is_empty() || (raw_key.is_empty() && reading_hira.is_empty()) {
                continue;
            }
            let count = count_str.trim().parse::<u32>().ok().unwrap_or(1).max(1);
            let last_seq = seq_str.trim().parse::<u64>().ok().unwrap_or(0);
            if last_seq > max_seq {
                max_seq = last_seq;
            }
            entries.push(HistoryEntry {
                reading_hira,
                raw_key,
                surface,
                count,
                last_seq,
            });
            if entries.len() >= MAX_HISTORY_ENTRIES {
                break;
            }
        }
        Self {
            entries,
            next_seq: max_seq,
        }
    }

    /// Atomically saves history using a PID + sequence-numbered temporary file.
    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let encoded = self.encode_tsv();
        let pid = std::process::id();
        let seq = HISTORY_SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let base_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("user_history.tsv");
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

    fn ranking_score(&self, entry: &HistoryEntry) -> i64 {
        let age = self.next_seq.saturating_sub(entry.last_seq).min(1_000_000) as i64;
        let freq_boost = (entry.count.min(10_000) as i64) * 20;
        freq_boost - age
    }

    fn evict_one(&mut self) {
        if self.entries.is_empty() {
            return;
        }
        let mut min_idx = 0usize;
        let mut min_key = eviction_key(&self.entries[0]);
        for (i, e) in self.entries.iter().enumerate().skip(1) {
            let k = eviction_key(e);
            if k < min_key {
                min_key = k;
                min_idx = i;
            }
        }
        self.entries.swap_remove(min_idx);
    }
}

fn eviction_key(e: &HistoryEntry) -> (u64, u64) {
    let score = e
        .last_seq
        .saturating_add((e.count.saturating_sub(1) as u64).saturating_mul(64));
    (score, e.last_seq)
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
    fn record_ranks_by_frequency_and_recency_and_deletes() {
        let mut h = UserHistory::new();
        h.record("ka", "か", "蚊");
        h.record("ka", "か", "可");
        assert_eq!(h.lookup_exact("か", 5), vec!["可", "蚊"]);

        // Frequent entry beats a slightly more recent single-hit entry
        for _ in 0..4 {
            h.record("ka", "か", "火");
        }
        h.record("ka", "か", "科");
        assert_eq!(h.lookup_exact("か", 2), vec!["火", "科"]);

        // Ctrl+Delete removes target entry only
        assert!(h.delete("か", "火"));
        assert!(!h.delete("か", "火"));
        assert_eq!(h.lookup_exact("か", 2), vec!["科", "可"]);
    }

    #[test]
    fn prefix_lookup_clear_and_file_roundtrip() {
        let mut h = UserHistory::new();
        h.record("otsukare", "おつかれ", "お疲れ様");
        h.record("otsukai", "おつかい", "お使い");
        h.record("kyou", "きょう", "今日");

        let prefs = h.lookup_prefix("otsu", "おつ", 5);
        assert_eq!(prefs.len(), 2);
        assert!(prefs.iter().any(|(r, s)| r == "おつかい" && s == "お使い"));
        assert!(prefs.iter().any(|(r, s)| r == "おつかれ" && s == "お疲れ様"));

        let path = std::env::temp_dir().join(format!("halfcut_hist_test_{}.tsv", std::process::id()));
        h.save_to_file(&path).expect("save");
        let loaded = UserHistory::load_from_file(&path).expect("load");
        let _ = fs::remove_file(&path);
        assert_eq!(h, loaded);

        h.clear();
        assert!(h.is_empty());
        assert!(h.lookup_exact("きょう", 5).is_empty());
    }

    #[test]
    fn eviction_bounds_history_and_keeps_frequent_entries() {
        let mut h = UserHistory::new();
        for _ in 0..20 {
            h.record("hot", "ほっと", "頻出語");
        }
        for i in 0..(MAX_HISTORY_ENTRIES + 50) {
            let r = format!("k{i}");
            let hira = format!("よみ{i}");
            let s = format!("語{i}");
            h.record(&r, &hira, &s);
        }
        assert_eq!(h.len(), MAX_HISTORY_ENTRIES);
        // Oldest low-frequency item is evicted, high-frequency item survives
        assert!(h.lookup_exact("よみ0", 1).is_empty());
        assert_eq!(h.lookup_exact("ほっと", 1), vec!["頻出語"]);
    }
}
