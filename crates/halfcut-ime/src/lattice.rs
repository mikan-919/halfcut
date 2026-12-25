//! Exact-reading Mozc OSS dictionary (`HCDICT01`) binary lexicon + Forward Viterbi &
//! Backward A* N-best Japanese Kana-Kanji lattice converter (`#![forbid(unsafe_code)]`, zero deps).

use std::cmp::{Ordering, Reverse};
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::user_lexicon::{ExpandedUserSpan, UserPos};

pub const HCDICT_MAGIC: [u8; 8] = *b"HCDICT01";
pub const HCDICT_V2_MAGIC: [u8; 8] = *b"HCDICT02";
const SURFACE_SAME_AS_READING: u16 = 0xFFFF;
const MAX_WORD_CHARS: usize = 24;
const MAX_SPAN_ENTRIES: usize = 128;
const MAX_FULL_SPAN_ENTRIES: usize = 128;
const UNKNOWN_CHAR_COST: i32 = 11_000;
const SYMBOL_CHAR_COST: i32 = 900;
const ASCII_RUN_COST: i32 = 2_200;
const MOZC_POS_ADVERB: u16 = 16;
const MOZC_POS_AUX_TA: u16 = 142;
const MOZC_POS_PARTICLE_TE: u16 = 348;
const MOZC_POS_ICHIDAN_BASE: u16 = 680;
const MOZC_POS_ICHIDAN_STEM: u16 = 694;
const MOZC_POS_ICHIDAN_IMP: u16 = 666;
const MOZC_POS_ICHIDAN_VOL: u16 = 687;
const MOZC_POS_ICHIDAN_HYP: u16 = 645;
const MOZC_POS_GODAN_KA_HYP: u16 = 720;
const MOZC_POS_GODAN_KA_BASE: u16 = 723;
const MOZC_POS_GODAN_KA_VOL: u16 = 724;
const MOZC_POS_GODAN_KA_IMPF: u16 = 725;
const MOZC_POS_GODAN_KA_ONBIN: u16 = 726;
const MOZC_POS_GODAN_KA_CONT: u16 = 727;
const MOZC_POS_GODAN_WA_HYP: u16 = 804;
const MOZC_POS_GODAN_WA_BASE: u16 = 813;
const MOZC_POS_GODAN_WA_VOL: u16 = 817;
const MOZC_POS_GODAN_WA_IMPF: u16 = 821;
const MOZC_POS_GODAN_WA_ONBIN: u16 = 825;
const MOZC_POS_GODAN_WA_CONT: u16 = 829;
const MOZC_POS_GODAN_HYP: u16 = 833;
const MOZC_POS_GODAN_IMP: u16 = 836;
const MOZC_POS_GODAN_BASE: u16 = 837;
const MOZC_POS_GODAN_VOL: u16 = 838;
const MOZC_POS_GODAN_IMPF: u16 = 839;
const MOZC_POS_GODAN_ONBIN: u16 = 841;
const MOZC_POS_GODAN_CONT: u16 = 842;
const MOZC_POS_NOUN_SAHEN: u16 = 1841;
const MOZC_POS_NOUN_GENERAL: u16 = 1851;
const MOZC_POS_NOUN_PROPER: u16 = 1920;
const MOZC_POS_ADJ_NA: u16 = 1931;
const MOZC_POS_ADJ_I_HYP: u16 = 2420;
const MOZC_POS_ADJ_I_BASE: u16 = 2425;
const MOZC_POS_ADJ_I_IMPF: u16 = 2439;
const MOZC_POS_ADJ_I_PAST: u16 = 2449;
const MOZC_POS_ADJ_I_CONT: u16 = 2454;
const MOZC_POS_ADJ_I_VOL: u16 = 2434;
const DOUBLE_SOKUON_BRIDGE_COST: i32 = 450;
const MAX_ASTAR_EXPANSIONS: usize = 2_000;

#[derive(Clone, Copy, Debug)]
struct EnWordEntry {
    word_off: u32,
    word_len: u16,
    tier: u8,
    flags: u8,
}

#[derive(Clone, Copy, Debug)]
struct ReadingBucket {
    reading_off: u32,
    reading_len: u16,
    entry_start: u32,
    entry_count: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct LexEntry {
    surface_off: u32,
    surface_len: u16,
    pub lid: u16,
    pub rid: u16,
    pub cost: i16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatticeSegment {
    pub reading: String,
    pub surface: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatticePath {
    pub surface: String,
    pub total_cost: i64,
    pub segments: Vec<LatticeSegment>,
}

#[derive(Clone, Debug)]
pub struct MozcLatticeDict {
    num_pos: usize,
    conn_costs: Vec<i16>,
    buckets: Vec<ReadingBucket>,
    entries: Vec<LexEntry>,
    readings_utf8: Vec<u8>,
    surfaces_utf8: Vec<u8>,
    en_entries: Vec<EnWordEntry>,
    en_words_utf8: Vec<u8>,
    known_kanji_bitmap: Vec<u64>, // 65536-bit BMP character presence bitmap (8 KiB)
}

fn fnv1a64_update(mut state: u64, bytes: &[u8]) -> u64 {
    for &b in bytes {
        state ^= b as u64;
        state = state.wrapping_mul(0x0000_0100_0000_01B3);
    }
    state
}

/// Discovers `halfcut_mozc.hcdict` across `HALFCUT_DICT`, `./models/`, executable ancestors,
/// `%LOCALAPPDATA%\halfcut\models`, and `%ProgramFiles%\halfcut\models`.
pub fn discover_default_dict_path() -> Option<PathBuf> {
    if let Ok(env_path) = std::env::var("HALFCUT_DICT")
        && !env_path.trim().is_empty()
    {
        let p = PathBuf::from(env_path);
        if p.is_file() {
            return Some(p);
        }
    }

    let name = "halfcut_mozc.hcdict";
    let local = PathBuf::from("models").join(name);
    if local.is_file() {
        return Some(local);
    }

    if let Ok(exe) = std::env::current_exe() {
        for ancestor in exe.ancestors().skip(1).take(4) {
            let p = ancestor.join("models").join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    for env_key in ["LOCALAPPDATA", "ProgramFiles"] {
        if let Some(base) = std::env::var_os(env_key)
            && !base.is_empty()
        {
            let p = PathBuf::from(base)
                .join("halfcut")
                .join("models")
                .join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    None
}

impl MozcLatticeDict {
    pub fn num_pos(&self) -> usize {
        self.num_pos
    }

    pub fn num_buckets(&self) -> usize {
        self.buckets.len()
    }

    pub fn num_entries(&self) -> usize {
        self.entries.len()
    }

    pub fn num_english_words(&self) -> usize {
        self.en_entries.len()
    }

    #[inline]
    fn en_entry_word(&self, e: &EnWordEntry) -> &str {
        let start = e.word_off as usize;
        let end = start + (e.word_len as usize);
        std::str::from_utf8(&self.en_words_utf8[start..end]).unwrap_or("")
    }

    /// Looks up a lowercased ASCII English word in the compiled SCOWL lexicon (`tier 1..=3`,
    /// where `1` is top everyday English, `2` is common, `3` is standard).
    pub fn lookup_english_tier(&self, lower_word: &str) -> Option<u8> {
        if self.en_entries.is_empty() || lower_word.is_empty() {
            return None;
        }
        let pos = self
            .en_entries
            .partition_point(|e| self.en_entry_word(e) < lower_word);
        let entry = self.en_entries.get(pos)?;
        if self.en_entry_word(entry) == lower_word {
            Some(entry.tier)
        } else {
            None
        }
    }

    /// Returns `true` if any compiled SCOWL English word starts with `lower_prefix`.
    pub fn has_english_prefix(&self, lower_prefix: &str) -> bool {
        if self.en_entries.is_empty() || lower_prefix.is_empty() {
            return false;
        }
        let pos = self
            .en_entries
            .partition_point(|e| self.en_entry_word(e) < lower_prefix);
        self.en_entries
            .get(pos)
            .is_some_and(|e| self.en_entry_word(e).starts_with(lower_prefix))
    }

    /// Returns the minimum single-word cost in the Mozc dictionary for an exact Hiragana reading,
    /// if that exact reading exists as a single dictionary bucket (`O(log N)`).
    pub fn min_exact_word_cost(&self, reading: &str) -> Option<i16> {
        if reading.is_empty() {
            return None;
        }
        let pos = self
            .buckets
            .partition_point(|b| self.bucket_reading(b) < reading);
        let bucket = self.buckets.get(pos)?;
        if self.bucket_reading(bucket) != reading || bucket.entry_count == 0 {
            return None;
        }
        self.entries
            .get(bucket.entry_start as usize)
            .map(|e| e.cost)
    }

    /// Returns `true` if `ch` is standard kana/ASCII/punctuation or appears in any dictionary surface.
    /// Blocks rare non-dictionary ghost CJK unified ideographs during shorthand neural rescue.
    pub fn is_valid_daily_char(&self, ch: char) -> bool {
        let cp = ch as u32;
        if cp <= 0x30FF || (0xFF00..=0xFFEF).contains(&cp) || (0x3000..=0x303F).contains(&cp) {
            return true;
        }
        if cp <= 0xFFFF {
            let idx = (cp as usize) >> 6;
            let bit = (cp as usize) & 63;
            return (self.known_kanji_bitmap[idx] & (1u64 << bit)) != 0;
        }
        false
    }

    #[inline]
    pub fn conn_cost(&self, prev_rid: u16, next_lid: u16) -> i32 {
        let r = prev_rid as usize;
        let l = next_lid as usize;
        if r < self.num_pos && l < self.num_pos {
            self.conn_costs[r * self.num_pos + l] as i32
        } else {
            6_000
        }
    }

    #[inline]
    fn bucket_reading(&self, b: &ReadingBucket) -> &str {
        let start = b.reading_off as usize;
        let end = start + (b.reading_len as usize);
        std::str::from_utf8(&self.readings_utf8[start..end]).unwrap_or("")
    }

    #[inline]
    fn entry_surface<'a>(&'a self, e: &LexEntry, reading: &'a str) -> &'a str {
        if e.surface_len == SURFACE_SAME_AS_READING {
            reading
        } else {
            let start = e.surface_off as usize;
            let end = start + (e.surface_len as usize);
            std::str::from_utf8(&self.surfaces_utf8[start..end]).unwrap_or(reading)
        }
    }

    fn build_bitmap(readings_utf8: &[u8], surfaces_utf8: &[u8]) -> Vec<u64> {
        let mut bm = vec![0u64; 1024];
        for blob in [readings_utf8, surfaces_utf8] {
            if let Ok(s) = std::str::from_utf8(blob) {
                for ch in s.chars() {
                    let cp = ch as u32;
                    if cp <= 0xFFFF {
                        bm[(cp as usize) >> 6] |= 1u64 << ((cp as usize) & 63);
                    }
                }
            }
        }
        bm
    }

    /// Compiles a Mozc OSS `dictionary_oss` directory (`connection_single_column.txt`,
    /// `dictionary00.txt`..`dictionary09.txt`, optional `aux_dictionary.tsv`) into `MozcLatticeDict`.
    pub fn compile_from_mozc_dir(mozc_dir: &Path) -> Result<Self, String> {
        Self::compile_from_dirs(mozc_dir, None)
    }

    /// Compiles a Mozc OSS `dictionary_oss` directory plus an optional SCOWL `final/` directory
    /// (`english-words.{10,20,35}`, `american-words.{10,20,35}`, `*-proper-names.{10,20,35}`)
    /// into a unified `HCDICT02` `MozcLatticeDict`.
    pub fn compile_from_dirs(mozc_dir: &Path, scowl_dir: Option<&Path>) -> Result<Self, String> {
        let conn_path = mozc_dir.join("connection_single_column.txt");
        let conn_raw = fs::read_to_string(&conn_path)
            .map_err(|e| format!("failed to read {}: {e}", conn_path.display()))?;
        let mut conn_lines = conn_raw.lines();
        let first_line = conn_lines
            .next()
            .ok_or_else(|| "empty connection_single_column.txt".to_string())?;
        let num_pos: usize = first_line
            .trim()
            .parse()
            .map_err(|_| format!("invalid num_pos header: {first_line}"))?;
        let expected_cells = num_pos
            .checked_mul(num_pos)
            .ok_or_else(|| "num_pos overflow".to_string())?;

        let mut conn_costs = Vec::with_capacity(expected_cells);
        for line in conn_lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val: i32 = trimmed
                .parse()
                .map_err(|_| format!("invalid connection cost: {trimmed}"))?;
            conn_costs.push(val.clamp(i16::MIN as i32, i16::MAX as i32) as i16);
        }
        if conn_costs.len() != expected_cells {
            return Err(format!(
                "connection matrix count mismatch: expected {expected_cells}, got {}",
                conn_costs.len()
            ));
        }

        // Collect (reading, cost, lid, rid, surface) tuples
        let mut raw_rows: Vec<(String, i16, u16, u16, String)> = Vec::with_capacity(1_300_000);
        let mut shard_names: Vec<String> =
            (0..10).map(|i| format!("dictionary{i:02}.txt")).collect();
        shard_names.push("aux_dictionary.tsv".to_string());

        for fname in shard_names {
            let fpath = mozc_dir.join(&fname);
            if !fpath.is_file() {
                continue;
            }
            let text = fs::read_to_string(&fpath)
                .map_err(|e| format!("failed to read {}: {e}", fpath.display()))?;
            for line in text.lines() {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let mut cols = line.split('\t');
                let (Some(reading), Some(lid_s), Some(rid_s), Some(cost_s), Some(surface)) = (
                    cols.next(),
                    cols.next(),
                    cols.next(),
                    cols.next(),
                    cols.next(),
                ) else {
                    continue;
                };
                if reading.is_empty()
                    || surface.is_empty()
                    || reading.len() > (u16::MAX as usize - 1)
                    || surface.len() >= (SURFACE_SAME_AS_READING as usize)
                {
                    continue;
                }
                let Ok(lid) = lid_s.parse::<u16>() else {
                    continue;
                };
                let Ok(rid) = rid_s.parse::<u16>() else {
                    continue;
                };
                let Ok(cost_i32) = cost_s.parse::<i32>() else {
                    continue;
                };
                if (lid as usize) >= num_pos || (rid as usize) >= num_pos {
                    continue;
                }
                let cost = cost_i32.clamp(i16::MIN as i32, i16::MAX as i32) as i16;
                raw_rows.push((reading.to_string(), cost, lid, rid, surface.to_string()));
            }
        }

        if raw_rows.is_empty() {
            return Err(format!(
                "no dictionary entries found under {}",
                mozc_dir.display()
            ));
        }

        // Sort lexicographically by UTF-8 reading, then ascending by word cost!
        raw_rows.sort_unstable_by(|a, b| {
            a.0.as_bytes()
                .cmp(b.0.as_bytes())
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
                .then_with(|| a.4.as_bytes().cmp(b.4.as_bytes()))
        });
        raw_rows.dedup_by(|a, b| a.0 == b.0 && a.2 == b.2 && a.3 == b.3 && a.4 == b.4);

        let mut readings_utf8 = Vec::with_capacity(8 * 1024 * 1024);
        let mut surfaces_utf8 = Vec::with_capacity(8 * 1024 * 1024);
        let mut buckets = Vec::new();
        let mut entries = Vec::with_capacity(raw_rows.len());

        let mut idx = 0;
        while idx < raw_rows.len() {
            let reading = &raw_rows[idx].0;
            let r_off = u32::try_from(readings_utf8.len())
                .map_err(|_| "readings blob exceeded 4 GiB".to_string())?;
            readings_utf8.extend_from_slice(reading.as_bytes());
            let r_len = reading.len() as u16;
            let e_start = entries.len() as u32;

            let mut end = idx;
            while end < raw_rows.len() && raw_rows[end].0 == *reading {
                let (_, cost, lid, rid, ref surface) = raw_rows[end];
                let (s_off, s_len) = if surface == reading {
                    (0u32, SURFACE_SAME_AS_READING)
                } else {
                    let off = u32::try_from(surfaces_utf8.len())
                        .map_err(|_| "surfaces blob exceeded 4 GiB".to_string())?;
                    surfaces_utf8.extend_from_slice(surface.as_bytes());
                    (off, surface.len() as u16)
                };
                entries.push(LexEntry {
                    surface_off: s_off,
                    surface_len: s_len,
                    lid,
                    rid,
                    cost,
                });
                end += 1;
            }

            let e_count = (entries.len() as u32) - e_start;
            buckets.push(ReadingBucket {
                reading_off: r_off,
                reading_len: r_len,
                entry_start: e_start,
                entry_count: e_count,
            });
            idx = end;
        }

        let (en_entries, en_words_utf8) = match scowl_dir {
            Some(dir) => Self::compile_scowl_dir(dir)?,
            None => (Vec::new(), Vec::new()),
        };

        let known_kanji_bitmap = Self::build_bitmap(&readings_utf8, &surfaces_utf8);
        Ok(Self {
            num_pos,
            conn_costs,
            buckets,
            entries,
            readings_utf8,
            surfaces_utf8,
            en_entries,
            en_words_utf8,
            known_kanji_bitmap,
        })
    }

    fn compile_scowl_dir(scowl_dir: &Path) -> Result<(Vec<EnWordEntry>, Vec<u8>), String> {
        let entries_dir = fs::read_dir(scowl_dir).map_err(|e| {
            format!(
                "failed to read SCOWL directory {}: {e}",
                scowl_dir.display()
            )
        })?;
        let mut raw_en: Vec<(String, u8)> = Vec::with_capacity(64_000);

        for item in entries_dir {
            let Ok(entry) = item else { continue };
            let fname = entry.file_name();
            let Some(name_str) = fname.to_str() else {
                continue;
            };
            let tier = if name_str.ends_with(".10") {
                1u8
            } else if name_str.ends_with(".20") {
                2u8
            } else if name_str.ends_with(".35") {
                3u8
            } else {
                continue;
            };
            let allowed_category = name_str.starts_with("english-words.")
                || name_str.starts_with("american-words.")
                || name_str.starts_with("english-proper-names.")
                || name_str.starts_with("american-proper-names.")
                || name_str.starts_with("australian_variant_2-proper-names.")
                || name_str.starts_with("english-abbreviations.")
                || name_str.starts_with("american-abbreviations.");
            if !allowed_category {
                continue;
            }
            let Ok(bytes) = fs::read(entry.path()) else {
                continue;
            };
            for raw_line in bytes.split(|&b| b == b'\n') {
                let mut line = raw_line;
                if line.last() == Some(&b'\r') {
                    line = &line[..line.len() - 1];
                }
                if line.len() < 2 || line.len() > 32 {
                    continue;
                }
                if !line.iter().all(|b| b.is_ascii_alphabetic()) {
                    continue;
                }
                let lower: String = line
                    .iter()
                    .map(|b| (*b as char).to_ascii_lowercase())
                    .collect();
                raw_en.push((lower, tier));
            }
        }

        raw_en.sort_unstable_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()).then(a.1.cmp(&b.1)));
        raw_en.dedup_by(|a, b| a.0 == b.0);

        let mut en_words_utf8 = Vec::with_capacity(raw_en.len() * 8);
        let mut en_entries = Vec::with_capacity(raw_en.len());
        for (word, tier) in raw_en {
            let off = u32::try_from(en_words_utf8.len())
                .map_err(|_| "SCOWL words blob overflow".to_string())?;
            en_words_utf8.extend_from_slice(word.as_bytes());
            en_entries.push(EnWordEntry {
                word_off: off,
                word_len: word.len() as u16,
                tier,
                flags: 0,
            });
        }
        Ok((en_entries, en_words_utf8))
    }

    /// Constructs a small in-memory dictionary directly from `(reading, lid, rid, cost, surface)`
    /// tuples and a flat `num_pos * num_pos` connection table (used in fast unit tests).
    pub fn from_in_memory(
        num_pos: usize,
        conn_costs: Vec<i16>,
        mut rows: Vec<(&str, u16, u16, i16, &str)>,
    ) -> Self {
        assert_eq!(conn_costs.len(), num_pos * num_pos);
        rows.sort_by(|a, b| {
            a.0.as_bytes()
                .cmp(b.0.as_bytes())
                .then_with(|| a.3.cmp(&b.3))
        });

        let mut readings_utf8 = Vec::new();
        let mut surfaces_utf8 = Vec::new();
        let mut buckets = Vec::new();
        let mut entries = Vec::new();

        let mut i = 0;
        while i < rows.len() {
            let r_str = rows[i].0;
            let r_off = readings_utf8.len() as u32;
            readings_utf8.extend_from_slice(r_str.as_bytes());
            let e_start = entries.len() as u32;
            let mut end = i;
            while end < rows.len() && rows[end].0 == r_str {
                let (_, lid, rid, cost, s_str) = rows[end];
                let (s_off, s_len) = if s_str == r_str {
                    (0, SURFACE_SAME_AS_READING)
                } else {
                    let off = surfaces_utf8.len() as u32;
                    surfaces_utf8.extend_from_slice(s_str.as_bytes());
                    (off, s_str.len() as u16)
                };
                entries.push(LexEntry {
                    surface_off: s_off,
                    surface_len: s_len,
                    lid,
                    rid,
                    cost,
                });
                end += 1;
            }
            buckets.push(ReadingBucket {
                reading_off: r_off,
                reading_len: r_str.len() as u16,
                entry_start: e_start,
                entry_count: (entries.len() as u32) - e_start,
            });
            i = end;
        }

        let known_kanji_bitmap = Self::build_bitmap(&readings_utf8, &surfaces_utf8);
        Self {
            num_pos,
            conn_costs,
            buckets,
            entries,
            readings_utf8,
            surfaces_utf8,
            en_entries: Vec::new(),
            en_words_utf8: Vec::new(),
            known_kanji_bitmap,
        }
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), String> {
        let is_v2 = !self.en_entries.is_empty();
        let header_size = if is_v2 { 44 } else { 36 };
        let conn_bytes_len = self.conn_costs.len() * 2;
        let buckets_bytes_len = self.buckets.len() * 16;
        let entries_bytes_len = self.entries.len() * 12;
        let en_entries_bytes_len = self.en_entries.len() * 8;
        let payload_cap = conn_bytes_len
            + buckets_bytes_len
            + entries_bytes_len
            + self.readings_utf8.len()
            + self.surfaces_utf8.len()
            + if is_v2 {
                en_entries_bytes_len + self.en_words_utf8.len()
            } else {
                0
            };

        let mut payload = Vec::with_capacity(payload_cap);
        for &c in &self.conn_costs {
            payload.extend_from_slice(&c.to_le_bytes());
        }
        for b in &self.buckets {
            payload.extend_from_slice(&b.reading_off.to_le_bytes());
            payload.extend_from_slice(&b.reading_len.to_le_bytes());
            payload.extend_from_slice(&0u16.to_le_bytes());
            payload.extend_from_slice(&b.entry_start.to_le_bytes());
            payload.extend_from_slice(&b.entry_count.to_le_bytes());
        }
        for e in &self.entries {
            payload.extend_from_slice(&e.surface_off.to_le_bytes());
            payload.extend_from_slice(&e.surface_len.to_le_bytes());
            payload.extend_from_slice(&e.lid.to_le_bytes());
            payload.extend_from_slice(&e.rid.to_le_bytes());
            payload.extend_from_slice(&e.cost.to_le_bytes());
        }
        payload.extend_from_slice(&self.readings_utf8);
        payload.extend_from_slice(&self.surfaces_utf8);
        if is_v2 {
            for en in &self.en_entries {
                payload.extend_from_slice(&en.word_off.to_le_bytes());
                payload.extend_from_slice(&en.word_len.to_le_bytes());
                payload.push(en.tier);
                payload.push(en.flags);
            }
            payload.extend_from_slice(&self.en_words_utf8);
        }

        let checksum = fnv1a64_update(0xCBF2_9CE4_8422_2325, &payload);

        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create dir {}: {e}", parent.display()))?;
        }
        let mut f = fs::File::create(path)
            .map_err(|e| format!("failed to create {}: {e}", path.display()))?;
        let mut header = Vec::with_capacity(header_size);
        header.extend_from_slice(if is_v2 {
            &HCDICT_V2_MAGIC
        } else {
            &HCDICT_MAGIC
        });
        header.extend_from_slice(&(self.num_pos as u32).to_le_bytes());
        header.extend_from_slice(&(self.buckets.len() as u32).to_le_bytes());
        header.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        header.extend_from_slice(&(self.readings_utf8.len() as u32).to_le_bytes());
        header.extend_from_slice(&(self.surfaces_utf8.len() as u32).to_le_bytes());
        if is_v2 {
            header.extend_from_slice(&(self.en_entries.len() as u32).to_le_bytes());
            header.extend_from_slice(&(self.en_words_utf8.len() as u32).to_le_bytes());
        }
        header.extend_from_slice(&checksum.to_le_bytes());

        f.write_all(&header)
            .and_then(|()| f.write_all(&payload))
            .map_err(|e| format!("failed to write {}: {e}", path.display()))
    }

    pub fn load_from_file(path: &Path) -> Result<Self, String> {
        let bytes =
            fs::read(path).map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        if bytes.len() < 36 {
            return Err(format!("truncated .hcdict file: {}", path.display()));
        }
        let is_v2 = if bytes[0..8] == HCDICT_MAGIC {
            false
        } else if bytes[0..8] == HCDICT_V2_MAGIC {
            if bytes.len() < 44 {
                return Err(format!("truncated HCDICT02 header: {}", path.display()));
            }
            true
        } else {
            return Err(format!("invalid .hcdict magic in {}", path.display()));
        };
        let header_size = if is_v2 { 44usize } else { 36usize };
        let read_u32 = |off: usize| -> u32 {
            u32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]])
        };
        let num_pos = read_u32(8) as usize;
        let num_buckets = read_u32(12) as usize;
        let num_entries = read_u32(16) as usize;
        let readings_len = read_u32(20) as usize;
        let surfaces_len = read_u32(24) as usize;
        let (num_en_words, en_words_len, checksum_off) = if is_v2 {
            (read_u32(28) as usize, read_u32(32) as usize, 36usize)
        } else {
            (0usize, 0usize, 28usize)
        };
        let expected_checksum = u64::from_le_bytes([
            bytes[checksum_off],
            bytes[checksum_off + 1],
            bytes[checksum_off + 2],
            bytes[checksum_off + 3],
            bytes[checksum_off + 4],
            bytes[checksum_off + 5],
            bytes[checksum_off + 6],
            bytes[checksum_off + 7],
        ]);

        let conn_count = num_pos
            .checked_mul(num_pos)
            .ok_or_else(|| "num_pos overflow".to_string())?;
        let conn_bytes = conn_count
            .checked_mul(2)
            .ok_or_else(|| "conn_bytes overflow".to_string())?;
        let buckets_bytes = num_buckets
            .checked_mul(16)
            .ok_or_else(|| "buckets_bytes overflow".to_string())?;
        let entries_bytes = num_entries
            .checked_mul(12)
            .ok_or_else(|| "entries_bytes overflow".to_string())?;
        let en_entries_bytes = num_en_words
            .checked_mul(8)
            .ok_or_else(|| "en_entries_bytes overflow".to_string())?;

        let expected_total = header_size
            .checked_add(conn_bytes)
            .and_then(|v| v.checked_add(buckets_bytes))
            .and_then(|v| v.checked_add(entries_bytes))
            .and_then(|v| v.checked_add(readings_len))
            .and_then(|v| v.checked_add(surfaces_len))
            .and_then(|v| v.checked_add(en_entries_bytes))
            .and_then(|v| v.checked_add(en_words_len))
            .ok_or_else(|| "section size overflow".to_string())?;
        if bytes.len() != expected_total {
            return Err(format!(
                "corrupt .hcdict size: expected {expected_total}, got {}",
                bytes.len()
            ));
        }

        let payload = &bytes[header_size..];
        let actual_checksum = fnv1a64_update(0xCBF2_9CE4_8422_2325, payload);
        if actual_checksum != expected_checksum {
            return Err(format!(
                "checksum mismatch in {}: expected {expected_checksum:#018x}, got {actual_checksum:#018x}",
                path.display()
            ));
        }

        let mut cursor = header_size;
        let mut conn_costs = Vec::with_capacity(conn_count);
        for &chunk in bytes[cursor..cursor + conn_bytes].as_chunks::<2>().0 {
            conn_costs.push(i16::from_le_bytes(chunk));
        }
        cursor += conn_bytes;

        let mut buckets = Vec::with_capacity(num_buckets);
        for &chunk in bytes[cursor..cursor + buckets_bytes].as_chunks::<16>().0 {
            let reading_off = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let reading_len = u16::from_le_bytes([chunk[4], chunk[5]]);
            let entry_start = u32::from_le_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]);
            let entry_count = u32::from_le_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]);
            if (reading_off as usize).saturating_add(reading_len as usize) > readings_len
                || (entry_start as usize).saturating_add(entry_count as usize) > num_entries
            {
                return Err("out-of-bounds bucket offset in .hcdict".to_string());
            }
            buckets.push(ReadingBucket {
                reading_off,
                reading_len,
                entry_start,
                entry_count,
            });
        }
        cursor += buckets_bytes;

        let mut entries = Vec::with_capacity(num_entries);
        for &chunk in bytes[cursor..cursor + entries_bytes].as_chunks::<12>().0 {
            let surface_off = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let surface_len = u16::from_le_bytes([chunk[4], chunk[5]]);
            let lid = u16::from_le_bytes([chunk[6], chunk[7]]);
            let rid = u16::from_le_bytes([chunk[8], chunk[9]]);
            let cost = i16::from_le_bytes([chunk[10], chunk[11]]);
            if surface_len != SURFACE_SAME_AS_READING
                && (surface_off as usize).saturating_add(surface_len as usize) > surfaces_len
            {
                return Err("out-of-bounds surface offset in .hcdict".to_string());
            }
            entries.push(LexEntry {
                surface_off,
                surface_len,
                lid,
                rid,
                cost,
            });
        }
        cursor += entries_bytes;

        let readings_slice = &bytes[cursor..cursor + readings_len];
        std::str::from_utf8(readings_slice)
            .map_err(|_| "invalid UTF-8 in readings_utf8".to_string())?;
        let readings_utf8 = readings_slice.to_vec();
        cursor += readings_len;

        let surfaces_slice = &bytes[cursor..cursor + surfaces_len];
        std::str::from_utf8(surfaces_slice)
            .map_err(|_| "invalid UTF-8 in surfaces_utf8".to_string())?;
        let surfaces_utf8 = surfaces_slice.to_vec();
        cursor += surfaces_len;

        let mut en_entries = Vec::with_capacity(num_en_words);
        let en_words_utf8 = if is_v2 && num_en_words > 0 {
            for &chunk in bytes[cursor..cursor + en_entries_bytes].as_chunks::<8>().0 {
                let word_off = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                let word_len = u16::from_le_bytes([chunk[4], chunk[5]]);
                let tier = chunk[6];
                let flags = chunk[7];
                if (word_off as usize).saturating_add(word_len as usize) > en_words_len {
                    return Err("out-of-bounds English word offset in HCDICT02".to_string());
                }
                en_entries.push(EnWordEntry {
                    word_off,
                    word_len,
                    tier,
                    flags,
                });
            }
            cursor += en_entries_bytes;
            let en_slice = &bytes[cursor..cursor + en_words_len];
            std::str::from_utf8(en_slice)
                .map_err(|_| "invalid UTF-8 in en_words_utf8".to_string())?;
            en_slice.to_vec()
        } else {
            Vec::new()
        };

        let known_kanji_bitmap = Self::build_bitmap(&readings_utf8, &surfaces_utf8);
        Ok(Self {
            num_pos,
            conn_costs,
            buckets,
            entries,
            readings_utf8,
            surfaces_utf8,
            en_entries,
            en_words_utf8,
            known_kanji_bitmap,
        })
    }

    /// Returns up to `max_results` distinct surfaces for exact reading `yomi_hira` directly from
    /// the Mozc dictionary bucket in ascending cost order (enabling 128-candidate single-kanji and
    /// homophone expansion beyond A* path limits).
    pub fn exact_reading_candidates(&self, yomi_hira: &str, max_results: usize) -> Vec<String> {
        if yomi_hira.is_empty() || max_results == 0 {
            return Vec::new();
        }
        let pos = self
            .buckets
            .partition_point(|b| self.bucket_reading(b) < yomi_hira);
        let Some(bucket) = self.buckets.get(pos) else {
            return Vec::new();
        };
        if self.bucket_reading(bucket) != yomi_hira || bucket.entry_count == 0 {
            return Vec::new();
        }
        let e_start = bucket.entry_start as usize;
        let e_end = e_start + (bucket.entry_count as usize);
        let mut out = Vec::with_capacity(max_results.min(bucket.entry_count as usize));
        for entry in &self.entries[e_start..e_end] {
            let surf = self.entry_surface(entry, yomi_hira);
            if !out.iter().any(|s: &String| s == surf) {
                out.push(surf.to_string());
                if out.len() >= max_results {
                    break;
                }
            }
        }
        out
    }

    /// Prefix lookup over the sorted Mozc buckets for predictive completion, returning up to
    /// `max_results` `(reading, surface)` pairs ranked by ascending word cost.
    pub fn lookup_prefix_candidates(
        &self,
        yomi_prefix: &str,
        max_results: usize,
    ) -> Vec<(String, String)> {
        if yomi_prefix.is_empty() || max_results == 0 || self.buckets.is_empty() {
            return Vec::new();
        }
        let Some((lo, hi, _)) = self.narrow_prefix_range(0, self.buckets.len(), yomi_prefix) else {
            return Vec::new();
        };
        let scan_limit = max_results.saturating_mul(64).clamp(256, 2048);
        let scan_end = hi.min(lo.saturating_add(scan_limit));
        let mut scored: Vec<(i16, usize, usize, &str)> = Vec::with_capacity(scan_end - lo);

        for b_idx in lo..scan_end {
            let bucket = &self.buckets[b_idx];
            if bucket.entry_count == 0 {
                continue;
            }
            let reading = self.bucket_reading(bucket);
            let e_start = bucket.entry_start as usize;
            let e_end = e_start + (bucket.entry_count as usize).min(2);
            for entry in &self.entries[e_start..e_end] {
                let surf = self.entry_surface(entry, reading);
                scored.push((entry.cost, reading.len(), b_idx, surf));
            }
        }
        scored.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)));

        let mut out = Vec::with_capacity(max_results.min(scored.len()));
        for (_, _, b_idx, surf) in scored {
            if out.iter().any(|(_, s): &(String, String)| s == surf) {
                continue;
            }
            let reading = self.bucket_reading(&self.buckets[b_idx]).to_string();
            out.push((reading, surf.to_string()));
            if out.len() >= max_results {
                break;
            }
        }
        out
    }

    /// Reverse-looks up the lowest-cost reading for `surface` (used by reconversion / 再変換).
    /// Falls back to Katakana-to-Hiragana conversion when no dictionary entry matches.
    pub fn reverse_lookup_reading(&self, surface: &str) -> Option<String> {
        if surface.is_empty() {
            return None;
        }
        let target_len = surface.len();
        let mut best: Option<(i16, usize)> = None;

        for (b_idx, bucket) in self.buckets.iter().enumerate() {
            let e_start = bucket.entry_start as usize;
            let e_end = e_start + (bucket.entry_count as usize);
            let same_len = bucket.reading_len as usize == target_len;
            for entry in &self.entries[e_start..e_end] {
                if let Some((best_cost, _)) = best
                    && entry.cost >= best_cost
                {
                    continue;
                }
                let matched = if entry.surface_len == SURFACE_SAME_AS_READING {
                    same_len && self.bucket_reading(bucket) == surface
                } else {
                    entry.surface_len as usize == target_len
                        && self.entry_surface(entry, "") == surface
                };
                if matched {
                    best = Some((entry.cost, b_idx));
                }
            }
        }

        if let Some((_, b_idx)) = best {
            return Some(self.bucket_reading(&self.buckets[b_idx]).to_string());
        }

        // Katakana -> Hiragana fallback
        let mut has_katakana = false;
        let mut hira = String::with_capacity(surface.len());
        for ch in surface.chars() {
            let cp = ch as u32;
            if (0x30A1..=0x30F6).contains(&cp) {
                has_katakana = true;
                hira.push(char::from_u32(cp - 0x60).unwrap_or(ch));
            } else if (0x3040..=0x309F).contains(&cp) || ch == 'ー' {
                hira.push(ch);
            } else {
                return None;
            }
        }
        has_katakana.then_some(hira)
    }

    /// Segments `yomi_hira` into natural Japanese bunsetsu (文節) by running Viterbi conversion
    /// and attaching dependent words (particles, auxiliary verbs, suffixes) to the preceding
    /// independent content word (and keeping prefixes attached to the following word).
    pub fn segment_reading_into_bunsetsu(
        &self,
        yomi_hira: &str,
        user_spans: &[ExpandedUserSpan],
    ) -> Vec<String> {
        if yomi_hira.is_empty() {
            return Vec::new();
        }
        let (_, best_tokens) = self.convert_nbest_internal(yomi_hira, 1, user_spans, &[]);
        if best_tokens.is_empty() {
            return vec![yomi_hira.to_string()];
        }

        let mut bunsetsu: Vec<String> = Vec::new();
        let mut prev_is_prefix = false;
        for tok in best_tokens {
            let is_dependent = !tok.is_user && is_mozc_dependent_pos(tok.lid);
            let is_prefix = !tok.is_user && is_mozc_prefix_pos(tok.rid);
            if bunsetsu.is_empty() || is_dependent || prev_is_prefix {
                if let Some(last) = bunsetsu.last_mut() {
                    last.push_str(&tok.reading);
                } else {
                    bunsetsu.push(tok.reading);
                }
            } else {
                bunsetsu.push(tok.reading);
            }
            prev_is_prefix = is_prefix;
        }
        bunsetsu
    }

    /// Runs exact-reading Forward Viterbi + Backward A* search over `yomi`, returning up to
    /// `max_candidates` distinct full-span surface strings in non-decreasing Mozc lattice cost order.
    pub fn convert_nbest(&self, yomi: &str, max_candidates: usize) -> Vec<LatticePath> {
        self.convert_nbest_extended(yomi, max_candidates, &[], &[])
    }

    /// Runs Viterbi + backward A* N-best conversion while injecting user-taught `(reading -> surface)`
    /// entries as high-priority noun spans so user feedback works seamlessly inside multi-word sentences.
    pub fn convert_nbest_with_user_entries(
        &self,
        yomi: &str,
        max_candidates: usize,
        user_entries: &[crate::user_lexicon::UserReadingSpan<'_>],
    ) -> Vec<LatticePath> {
        if user_entries.is_empty() {
            return self.convert_nbest_extended(yomi, max_candidates, &[], &[]);
        }
        let expanded: Vec<ExpandedUserSpan> = user_entries
            .iter()
            .enumerate()
            .map(|(priority, ue)| ExpandedUserSpan {
                reading: ue.reading.to_string(),
                surface: ue.surface.to_string(),
                pos: UserPos::Noun,
                priority,
            })
            .collect();
        self.convert_nbest_extended(yomi, max_candidates, &expanded, &[])
    }

    /// Extended Viterbi + Backward A* N-best conversion supporting POS-aware conjugation-expanded
    /// user dictionary spans (indexed by first char for fast lookup) and suppression pairs.
    pub fn convert_nbest_extended(
        &self,
        yomi_hira: &str,
        nbest: usize,
        user_spans: &[ExpandedUserSpan],
        suppressed: &[(&str, &str)],
    ) -> Vec<LatticePath> {
        self.convert_nbest_internal(yomi_hira, nbest, user_spans, suppressed)
            .0
    }

    fn convert_nbest_internal(
        &self,
        yomi: &str,
        max_candidates: usize,
        user_entries: &[ExpandedUserSpan],
        suppressed: &[(&str, &str)],
    ) -> (Vec<LatticePath>, Vec<TokenPosInfo>) {
        if yomi.is_empty() || max_candidates == 0 {
            return (Vec::new(), Vec::new());
        }

        let mut char_byte_offsets: Vec<usize> = yomi.char_indices().map(|(i, _)| i).collect();
        let chars: Vec<char> = yomi.chars().collect();
        let n_chars = chars.len();
        char_byte_offsets.push(yomi.len());

        // Index user spans by first character for O(1) lookup at each position `i`
        let user_by_first_char: HashMap<char, Vec<&ExpandedUserSpan>> = if user_entries.is_empty() {
            HashMap::new()
        } else {
            let mut map: HashMap<char, Vec<&ExpandedUserSpan>> = HashMap::new();
            for ue in user_entries {
                if let Some(first) = ue.reading.chars().next() {
                    map.entry(first).or_default().push(ue);
                }
            }
            map
        };

        let suppressed_set: HashSet<(&str, &str)> = if suppressed.is_empty() {
            HashSet::new()
        } else {
            suppressed.iter().copied().collect()
        };

        #[derive(Clone, Debug)]
        struct Node {
            start_char: usize,
            end_char: usize,
            lid: u16,
            rid: u16,
            word_cost: i32,
            surface_start: usize,
            surface_end: usize,
            from_dict_entry: Option<(usize, usize)>, // (entry_idx, reading_byte_start..end)
            is_user: bool,
            min_prefix_cost: i64,
        }

        let mut arena_surfaces = String::new();
        let mut nodes: Vec<Node> = Vec::with_capacity(n_chars * 16 + 2);
        // Node 0 = BOS at char 0
        nodes.push(Node {
            start_char: 0,
            end_char: 0,
            lid: 0,
            rid: 0,
            word_cost: 0,
            surface_start: 0,
            surface_end: 0,
            from_dict_entry: None,
            is_user: false,
            min_prefix_cost: 0,
        });

        let mut ending_at: Vec<Vec<usize>> = vec![Vec::new(); n_chars + 1];
        let mut starting_at: Vec<Vec<usize>> = vec![Vec::new(); n_chars + 1];
        ending_at[0].push(0);

        for i in 0..n_chars {
            let b_start = char_byte_offsets[i];
            let max_j = (i + MAX_WORD_CHARS).min(n_chars);
            let mut covered_single_char = false;

            if let Some(candidates) = user_by_first_char.get(&chars[i]) {
                let rem = &yomi[b_start..];
                for ue in candidates {
                    if !ue.reading.is_empty() && rem.starts_with(ue.reading.as_str()) {
                        let read_chars = ue.reading.chars().count();
                        let j = i + read_chars;
                        if read_chars == 0 || j > n_chars {
                            continue;
                        }
                        if !suppressed_set.is_empty()
                            && suppressed_set.contains(&(ue.reading.as_str(), ue.surface.as_str()))
                        {
                            continue;
                        }
                        let s_start = arena_surfaces.len();
                        arena_surfaces.push_str(&ue.surface);
                        let s_end = arena_surfaces.len();
                        let user_cost = -8_000i32 + (ue.priority.min(64) as i32) * 25;
                        let pos_pairs = user_pos_to_mozc_ids(ue.pos, &ue.reading, self.num_pos);
                        for &(lid, rid) in pos_pairs {
                            let node_id = nodes.len();
                            nodes.push(Node {
                                start_char: i,
                                end_char: j,
                                lid,
                                rid,
                                word_cost: user_cost,
                                surface_start: s_start,
                                surface_end: s_end,
                                from_dict_entry: None,
                                is_user: true,
                                min_prefix_cost: i64::MAX / 4,
                            });
                            starting_at[i].push(node_id);
                            ending_at[j].push(node_id);
                        }
                        if j == i + 1 {
                            covered_single_char = true;
                        }
                    }
                }
            }

            for j in (i + 1)..=max_j {
                let b_end = char_byte_offsets[j];
                let span_yomi = &yomi[b_start..b_end];

                // Prefix binary search via partition_point: if no bucket even starts with
                // `span_yomi`, no longer `j` can match either — break immediately!
                let pos = self
                    .buckets
                    .partition_point(|b| self.bucket_reading(b) < span_yomi);
                if pos >= self.buckets.len() {
                    break;
                }
                let b_reading = self.bucket_reading(&self.buckets[pos]);
                if !b_reading.starts_with(span_yomi) {
                    break;
                }
                if b_reading != span_yomi {
                    continue;
                }

                let bucket = &self.buckets[pos];
                let limit = if i == 0 && j == n_chars {
                    MAX_FULL_SPAN_ENTRIES
                } else {
                    MAX_SPAN_ENTRIES
                };
                let e_start = bucket.entry_start as usize;
                let e_end = e_start + (bucket.entry_count as usize).min(limit);

                let mut added_any = false;
                for (e_idx, entry) in self.entries[e_start..e_end].iter().enumerate() {
                    if !suppressed_set.is_empty() {
                        let surf = self.entry_surface(entry, span_yomi);
                        if suppressed_set.contains(&(span_yomi, surf)) {
                            continue;
                        }
                    }
                    let node_id = nodes.len();
                    nodes.push(Node {
                        start_char: i,
                        end_char: j,
                        lid: entry.lid,
                        rid: entry.rid,
                        word_cost: entry.cost as i32,
                        surface_start: b_start,
                        surface_end: b_end,
                        from_dict_entry: Some((e_start + e_idx, pos)),
                        is_user: false,
                        min_prefix_cost: i64::MAX / 4,
                    });
                    starting_at[i].push(node_id);
                    ending_at[j].push(node_id);
                    added_any = true;
                }
                if j == i + 1 && added_any {
                    covered_single_char = true;
                }
            }

            // Contiguous ASCII / English / URL / CLI flag run (e.g. "google", "GitHub",
            // "I want to go", "https://...", "--default-user-delta").
            // Assigned Mozc noun POS IDs (`名詞,一般` 1851 & `名詞,サ変接続` 1841) so particles
            // (`は`/`が`/`を`/`に`/`で`/`の`) and `する`/`して` link with natural Japanese grammar!
            if chars[i].is_ascii() && (i == 0 || !chars[i - 1].is_ascii()) {
                let mut j = i + 1;
                while j < n_chars && chars[j].is_ascii() {
                    j += 1;
                }
                let b_end = char_byte_offsets[j];
                let s_start = arena_surfaces.len();
                arena_surfaces.push_str(&yomi[b_start..b_end]);
                let s_end = arena_surfaces.len();

                let pos_pairs: &[(u16, u16)] = if self.num_pos > (MOZC_POS_NOUN_GENERAL as usize) {
                    &[
                        (MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL),
                        (MOZC_POS_NOUN_SAHEN, MOZC_POS_NOUN_SAHEN),
                    ]
                } else {
                    &[(0, 0)]
                };
                for &(lid, rid) in pos_pairs {
                    let node_id = nodes.len();
                    nodes.push(Node {
                        start_char: i,
                        end_char: j,
                        lid,
                        rid,
                        word_cost: ASCII_RUN_COST,
                        surface_start: s_start,
                        surface_end: s_end,
                        from_dict_entry: None,
                        is_user: false,
                        min_prefix_cost: i64::MAX / 4,
                    });
                    starting_at[i].push(node_id);
                    ending_at[j].push(node_id);
                }
                if j == i + 1 {
                    covered_single_char = true;
                }
            }

            // Redundant double-sokuon bridge (`いっった` -> forwards incoming verb `rid` across
            // the extra `'っ'` so `言っ` + `っ` + `た` keeps grammatical verb-to-`た` linkage!).
            if i > 0 && chars[i] == 'っ' && chars[i - 1] == 'っ' {
                let mut forwarded_rids = Vec::<u16>::new();
                for &prev_id in &ending_at[i] {
                    let prev_rid = nodes[prev_id].rid;
                    if prev_rid != 0 && !forwarded_rids.contains(&prev_rid) {
                        forwarded_rids.push(prev_rid);
                        if forwarded_rids.len() >= 4 {
                            break;
                        }
                    }
                }
                let s_start = arena_surfaces.len();
                arena_surfaces.push('っ');
                let s_end = arena_surfaces.len();
                for rid in forwarded_rids {
                    let node_id = nodes.len();
                    nodes.push(Node {
                        start_char: i,
                        end_char: i + 1,
                        lid: rid,
                        rid,
                        word_cost: DOUBLE_SOKUON_BRIDGE_COST,
                        surface_start: s_start,
                        surface_end: s_end,
                        from_dict_entry: None,
                        is_user: false,
                        min_prefix_cost: i64::MAX / 4,
                    });
                    starting_at[i].push(node_id);
                    ending_at[i + 1].push(node_id);
                    covered_single_char = true;
                }
            }

            // Guaranteed 1-char literal connectivity fallback
            if !covered_single_char {
                let b_end = char_byte_offsets[i + 1];
                let s_start = arena_surfaces.len();
                arena_surfaces.push_str(&yomi[b_start..b_end]);
                let s_end = arena_surfaces.len();
                let sym_cost = if is_passthrough_symbol_char(chars[i]) {
                    SYMBOL_CHAR_COST
                } else {
                    UNKNOWN_CHAR_COST
                };
                let node_id = nodes.len();
                nodes.push(Node {
                    start_char: i,
                    end_char: i + 1,
                    lid: 0,
                    rid: 0,
                    word_cost: sym_cost,
                    surface_start: s_start,
                    surface_end: s_end,
                    from_dict_entry: None,
                    is_user: false,
                    min_prefix_cost: i64::MAX / 4,
                });
                starting_at[i].push(node_id);
                ending_at[i + 1].push(node_id);
            }
        }

        // Forward Viterbi DP (`min_prefix_cost[node]`)
        for pos in 0..n_chars {
            if ending_at[pos].is_empty() || starting_at[pos].is_empty() {
                continue;
            }
            for &next_id in &starting_at[pos] {
                let next_lid = nodes[next_id].lid;
                let w_cost = nodes[next_id].word_cost as i64;
                let is_sokuon_bridge = nodes[next_id].from_dict_entry.is_none()
                    && !nodes[next_id].is_user
                    && nodes[next_id].word_cost == DOUBLE_SOKUON_BRIDGE_COST;

                let mut best = i64::MAX / 4;
                for &prev_id in &ending_at[pos] {
                    let prev_cost = nodes[prev_id].min_prefix_cost;
                    if prev_cost >= i64::MAX / 8 {
                        continue;
                    }
                    let prev_rid = nodes[prev_id].rid;
                    let c_cost = if is_sokuon_bridge {
                        if prev_rid == next_lid { 0 } else { 10_000 }
                    } else if (nodes[next_id].from_dict_entry.is_none()
                        && !nodes[next_id].is_user
                        && nodes[next_id].word_cost == SYMBOL_CHAR_COST)
                        || (nodes[prev_id].from_dict_entry.is_none()
                            && !nodes[prev_id].is_user
                            && nodes[prev_id].word_cost == SYMBOL_CHAR_COST)
                    {
                        // Standalone symbols (`→`, `←`, `『`, `…`) act as clause resets (`BOS/EOS`)!
                        if nodes[next_id].from_dict_entry.is_none()
                            && !nodes[next_id].is_user
                            && nodes[next_id].word_cost == SYMBOL_CHAR_COST
                        {
                            self.conn_cost(prev_rid, 0) as i64
                        } else {
                            self.conn_cost(0, next_lid) as i64
                        }
                    } else {
                        self.conn_cost(prev_rid, next_lid) as i64
                    };
                    let cand = prev_cost + c_cost + w_cost;
                    if cand < best {
                        best = cand;
                    }
                }
                nodes[next_id].min_prefix_cost = best;
            }
        }

        // Backward A* exact N-best path search from EOS (`pos == n_chars`, `eos_lid = 0`)
        #[derive(Clone, Eq, PartialEq)]
        struct AStarState {
            f_cost: i64,
            g_suffix: i64,
            node_id: usize,
            tail_nodes: Vec<usize>,
        }

        impl Ord for AStarState {
            fn cmp(&self, other: &Self) -> Ordering {
                self.f_cost
                    .cmp(&other.f_cost)
                    .then_with(|| self.g_suffix.cmp(&other.g_suffix))
                    .then_with(|| self.node_id.cmp(&other.node_id))
            }
        }

        impl PartialOrd for AStarState {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let mut heap: BinaryHeap<Reverse<AStarState>> = BinaryHeap::new();
        for &last_id in &ending_at[n_chars] {
            let prefix = nodes[last_id].min_prefix_cost;
            if prefix >= i64::MAX / 8 {
                continue;
            }
            let eos_conn = self.conn_cost(nodes[last_id].rid, 0) as i64;
            heap.push(Reverse(AStarState {
                f_cost: prefix + eos_conn,
                g_suffix: eos_conn,
                node_id: last_id,
                tail_nodes: vec![last_id],
            }));
        }

        let node_surface = |n: &Node| -> &str {
            if let Some((entry_idx, _)) = n.from_dict_entry {
                let reading_slice = &yomi[n.surface_start..n.surface_end];
                self.entry_surface(&self.entries[entry_idx], reading_slice)
            } else {
                &arena_surfaces[n.surface_start..n.surface_end]
            }
        };

        let mut results: Vec<LatticePath> = Vec::with_capacity(max_candidates);
        let mut best_tokens: Vec<TokenPosInfo> = Vec::new();
        let mut expansions = 0usize;
        let expansion_limit = MAX_ASTAR_EXPANSIONS.max(max_candidates.saturating_mul(24));

        while let Some(Reverse(state)) = heap.pop() {
            expansions += 1;
            if expansions > expansion_limit {
                break;
            }

            let cur = &nodes[state.node_id];
            if cur.start_char == 0 {
                // Reached first word right after BOS (`prev_id == 0`)!
                let mut full_surface = String::with_capacity(yomi.len());
                let mut segments = Vec::with_capacity(state.tail_nodes.len());
                let capture_tokens = results.is_empty();
                if capture_tokens {
                    best_tokens.reserve(state.tail_nodes.len());
                }
                for &nid in state.tail_nodes.iter().rev() {
                    let nd = &nodes[nid];
                    let r_slice =
                        &yomi[char_byte_offsets[nd.start_char]..char_byte_offsets[nd.end_char]];
                    let s_slice = node_surface(nd);
                    full_surface.push_str(s_slice);
                    segments.push(LatticeSegment {
                        reading: r_slice.to_string(),
                        surface: s_slice.to_string(),
                    });
                    if capture_tokens {
                        best_tokens.push(TokenPosInfo {
                            reading: r_slice.to_string(),
                            lid: nd.lid,
                            rid: nd.rid,
                            is_user: nd.is_user,
                        });
                    }
                }

                if !results.iter().any(|p| p.surface == full_surface) {
                    results.push(LatticePath {
                        surface: full_surface,
                        total_cost: state.f_cost,
                        segments,
                    });
                    if results.len() >= max_candidates {
                        break;
                    }
                }
                continue;
            }

            let is_sokuon_bridge = cur.from_dict_entry.is_none()
                && !cur.is_user
                && cur.word_cost == DOUBLE_SOKUON_BRIDGE_COST;
            let g_including_cur = state.g_suffix + (cur.word_cost as i64);

            for &prev_id in &ending_at[cur.start_char] {
                if prev_id == 0 {
                    continue;
                }
                let prev = &nodes[prev_id];
                if prev.min_prefix_cost >= i64::MAX / 8 {
                    continue;
                }
                let c_cost = if is_sokuon_bridge {
                    if prev.rid == cur.lid { 0 } else { 10_000 }
                } else if (cur.from_dict_entry.is_none()
                    && !cur.is_user
                    && cur.word_cost == SYMBOL_CHAR_COST)
                    || (prev.from_dict_entry.is_none()
                        && !prev.is_user
                        && prev.word_cost == SYMBOL_CHAR_COST)
                {
                    if cur.from_dict_entry.is_none()
                        && !cur.is_user
                        && cur.word_cost == SYMBOL_CHAR_COST
                    {
                        self.conn_cost(prev.rid, 0) as i64
                    } else {
                        self.conn_cost(0, cur.lid) as i64
                    }
                } else {
                    self.conn_cost(prev.rid, cur.lid) as i64
                };
                let next_g = g_including_cur + c_cost;
                let next_f = prev.min_prefix_cost + next_g;
                let mut next_tail = Vec::with_capacity(state.tail_nodes.len() + 1);
                next_tail.extend_from_slice(&state.tail_nodes);
                next_tail.push(prev_id);
                heap.push(Reverse(AStarState {
                    f_cost: next_f,
                    g_suffix: next_g,
                    node_id: prev_id,
                    tail_nodes: next_tail,
                }));
            }
        }

        (results, best_tokens)
    }

    /// Monotonically narrows `[parent_lo..parent_hi]` over `self.buckets` to the subrange of
    /// dictionary readings starting with `prefix` (`O(log(parent_hi - parent_lo))`), also returning
    /// `Some(exact_bucket_idx)` if `prefix` itself is an exact reading bucket.
    fn narrow_prefix_range(
        &self,
        parent_lo: usize,
        parent_hi: usize,
        prefix: &str,
    ) -> Option<(usize, usize, Option<usize>)> {
        if parent_lo >= parent_hi || prefix.is_empty() {
            return None;
        }
        let sub = &self.buckets[parent_lo..parent_hi];
        let rel_lo = sub.partition_point(|b| self.bucket_reading(b) < prefix);
        let lo = parent_lo + rel_lo;
        if lo >= parent_hi || !self.bucket_reading(&self.buckets[lo]).starts_with(prefix) {
            return None;
        }
        let tail = &self.buckets[lo..parent_hi];
        let rel_hi = tail.partition_point(|b| self.bucket_reading(b).starts_with(prefix));
        let hi = lo + rel_hi;
        let exact = (self.bucket_reading(&self.buckets[lo]) == prefix).then_some(lo);
        Some((lo, hi, exact))
    }

    /// Prefix-pruned vowel-insertion / consonant-subsequence Mozc lattice converter
    /// (`anmrsgkhni` -> `あんまりすごくはない`, `nhng` -> `日本語`, `rgt` -> `ありがとう`,
    /// `knnchwa` -> `こんにちは`, `tkyo` -> `東京`).
    ///
    /// Operates directly over the existing sorted `buckets` table (`0 B` extra dictionary size)
    /// via monotonic 2-binary-search prefix range narrowing + Mozc's `2,672 x 2,672` POS
    /// connection matrix + Backward A* exact N-best path extraction.
    pub fn convert_shorthand_nbest(
        &self,
        raw_input: &str,
        max_candidates: usize,
    ) -> Vec<LatticePath> {
        self.convert_shorthand_nbest_with_user(raw_input, max_candidates, &[], &[])
    }

    /// Shorthand consonant-subsequence / vowel-insertion lattice converter that also consults
    /// conjugation-expanded user dictionary spans (even for words absent from Mozc's built-in
    /// lexicon) and excludes suppressed `(reading, surface)` pairs.
    pub fn convert_shorthand_nbest_with_user(
        &self,
        raw_keys: &str,
        nbest: usize,
        user_spans: &[ExpandedUserSpan],
        suppressed: &[(&str, &str)],
    ) -> Vec<LatticePath> {
        let raw_input = raw_keys;
        let max_candidates = nbest;
        const MAX_SHORTHAND_SPAN_BYTES: usize = 12;
        const SHORTHAND_BEAM_WIDTH: usize = 48;
        const BEAM_COST_WINDOW: i32 = 1_600;
        const VOWEL_DROP_COST: i32 = 420;
        const CODA_DROP_COST: i32 = 520;
        const INIT_VOWEL_DROP_COST: i32 = 950;
        const WA_PARTICLE_HA_PENALTY: i32 = 250;
        const SINGLE_MORA_DROPPED_KANJI_PENALTY: i32 = 2_400;
        const MAX_DROPPED_SPAN_ENTRIES: usize = 5;
        const MAX_EXACT_SHORTHAND_ENTRIES: usize = 16;
        const MAX_DROPPED_MULTI_ENTRY_COST: i16 = 6_800;

        if raw_input.is_empty()
            || max_candidates == 0
            || (self.buckets.is_empty() && user_spans.is_empty())
        {
            return Vec::new();
        }

        // Sort user span indices by UTF-8 reading bytes so shorthand beam can narrow both
        // Mozc buckets and custom user dictionary spans in logarithmic time.
        let sorted_user: Vec<&ExpandedUserSpan> = if user_spans.is_empty() {
            Vec::new()
        } else {
            let mut v: Vec<&ExpandedUserSpan> = user_spans
                .iter()
                .filter(|s| !s.reading.is_empty())
                .collect();
            v.sort_unstable_by(|a, b| a.reading.as_bytes().cmp(b.reading.as_bytes()));
            v
        };
        let total_user = sorted_user.len();

        let suppressed_set: HashSet<(&str, &str)> = if suppressed.is_empty() {
            HashSet::new()
        } else {
            suppressed.iter().copied().collect()
        };

        // Normalize ASCII letters to lowercase while preserving non-ASCII UTF-8 bytes
        // (e.g. mixed Hiragana + shorthand or punctuation). Keep exact byte offsets into
        // `norm` (ASCII letters are 1 byte both before and after lowercasing!).
        let norm: String = raw_input
            .chars()
            .map(|c| {
                if c.is_ascii_alphabetic() {
                    c.to_ascii_lowercase()
                } else {
                    c
                }
            })
            .collect();
        let bytes = norm.as_bytes();
        let n = bytes.len();

        #[derive(Clone)]
        struct PrefixBeamState {
            reading: String,
            lo: usize,
            hi: usize,
            u_lo: usize,
            u_hi: usize,
            drop_cost: i32,
            last_vowel_group: u8, // 0 = none, 1 = o/ょ-col (allows +う), 2 = e-col (allows +い)
        }

        #[derive(Clone, Debug)]
        struct ShNode {
            start_byte: usize,
            lid: u16,
            rid: u16,
            word_cost: i32,
            reading_start: usize,
            reading_end: usize,
            surface_start: usize,
            surface_end: usize,
            entry_idx: Option<usize>,
            min_prefix_cost: i64,
        }

        let mut arena_readings = String::with_capacity(n * 8);
        let mut arena_surfaces = String::with_capacity(n * 4);
        let mut nodes: Vec<ShNode> = Vec::with_capacity(n * 24 + 2);
        nodes.push(ShNode {
            start_byte: 0,
            lid: 0,
            rid: 0,
            word_cost: 0,
            reading_start: 0,
            reading_end: 0,
            surface_start: 0,
            surface_end: 0,
            entry_idx: None,
            min_prefix_cost: 0,
        });

        let mut ending_at: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        let mut starting_at: Vec<Vec<usize>> = vec![Vec::new(); n + 1];
        ending_at[0].push(0);

        let total_buckets = self.buckets.len();

        for i in 0..n {
            if !norm.is_char_boundary(i) {
                continue;
            }
            if ending_at[i].is_empty() && i > 0 {
                // Keep lattice connected even if an earlier byte only had multi-byte transitions
            }

            // Fast path: if `norm[i..]` starts with an already-converted non-ASCII Hiragana char,
            // match contiguous non-ASCII prefixes directly against `self.buckets` and `sorted_user`!
            let first_ch = norm[i..].chars().next().unwrap_or('\0');
            if !first_ch.is_ascii() {
                let mut covered_one = false;
                let mut cur_lo = 0usize;
                let mut cur_hi = total_buckets;
                let mut cur_u_lo = 0usize;
                let mut cur_u_hi = total_user;
                for (rel_off, ch) in norm[i..].char_indices() {
                    if ch.is_ascii() {
                        break;
                    }
                    let j = i + rel_off + ch.len_utf8();
                    let span_hira = &norm[i..j];
                    let mozc_hit = self.narrow_prefix_range(cur_lo, cur_hi, span_hira);
                    let user_hit = narrow_user_prefix_range(&sorted_user, cur_u_lo, cur_u_hi, span_hira);
                    if mozc_hit.is_none() && user_hit.is_none() {
                        break;
                    }
                    if let Some((lo, hi, exact)) = mozc_hit {
                        cur_lo = lo;
                        cur_hi = hi;
                        if let Some(b_idx) = exact {
                            let bucket = &self.buckets[b_idx];
                            let e_start = bucket.entry_start as usize;
                            let e_end = e_start
                                + (bucket.entry_count as usize).min(MAX_EXACT_SHORTHAND_ENTRIES);
                            let r_start = arena_readings.len();
                            arena_readings.push_str(span_hira);
                            let r_end = arena_readings.len();
                            let mut added_any = false;
                            for (k, entry) in self.entries[e_start..e_end].iter().enumerate() {
                                if !suppressed_set.is_empty() {
                                    let surf = self.entry_surface(entry, span_hira);
                                    if suppressed_set.contains(&(span_hira, surf)) {
                                        continue;
                                    }
                                }
                                let nid = nodes.len();
                                nodes.push(ShNode {
                                    start_byte: i,
                                    lid: entry.lid,
                                    rid: entry.rid,
                                    word_cost: entry.cost as i32,
                                    reading_start: r_start,
                                    reading_end: r_end,
                                    surface_start: 0,
                                    surface_end: 0,
                                    entry_idx: Some(e_start + k),
                                    min_prefix_cost: i64::MAX / 4,
                                });
                                starting_at[i].push(nid);
                                ending_at[j].push(nid);
                                added_any = true;
                            }
                            if rel_off == 0 && added_any {
                                covered_one = true;
                            }
                        }
                    } else {
                        cur_lo = cur_hi;
                    }
                    if let Some((u_lo, u_hi, Some((eu_lo, eu_hi)))) = user_hit {
                        cur_u_lo = u_lo;
                        cur_u_hi = u_hi;
                        let r_start = arena_readings.len();
                        arena_readings.push_str(span_hira);
                        let r_end = arena_readings.len();
                        for ue in &sorted_user[eu_lo..eu_hi] {
                            if !suppressed_set.is_empty()
                                && suppressed_set.contains(&(ue.reading.as_str(), ue.surface.as_str()))
                            {
                                continue;
                            }
                            let s_start = arena_surfaces.len();
                            arena_surfaces.push_str(&ue.surface);
                            let s_end = arena_surfaces.len();
                            let u_cost = -8_000i32 + (ue.priority.min(64) as i32) * 25;
                            for &(lid, rid) in user_pos_to_mozc_ids(ue.pos, &ue.reading, self.num_pos) {
                                let nid = nodes.len();
                                nodes.push(ShNode {
                                    start_byte: i,
                                    lid,
                                    rid,
                                    word_cost: u_cost,
                                    reading_start: r_start,
                                    reading_end: r_end,
                                    surface_start: s_start,
                                    surface_end: s_end,
                                    entry_idx: None,
                                    min_prefix_cost: i64::MAX / 4,
                                });
                                starting_at[i].push(nid);
                                ending_at[j].push(nid);
                            }
                            if rel_off == 0 {
                                covered_one = true;
                            }
                        }
                    } else if let Some((u_lo, u_hi, None)) = user_hit {
                        cur_u_lo = u_lo;
                        cur_u_hi = u_hi;
                    } else {
                        cur_u_lo = cur_u_hi;
                    }
                }
                if !covered_one {
                    let j = i + first_ch.len_utf8();
                    let r_start = arena_readings.len();
                    arena_readings.push(first_ch);
                    let r_end = arena_readings.len();
                    let s_start = arena_surfaces.len();
                    arena_surfaces.push(first_ch);
                    let s_end = arena_surfaces.len();
                    let sym_cost = if is_passthrough_symbol_char(first_ch) {
                        SYMBOL_CHAR_COST
                    } else {
                        UNKNOWN_CHAR_COST
                    };
                    let nid = nodes.len();
                    nodes.push(ShNode {
                        start_byte: i,
                        lid: 0,
                        rid: 0,
                        word_cost: sym_cost,
                        reading_start: r_start,
                        reading_end: r_end,
                        surface_start: s_start,
                        surface_end: s_end,
                        entry_idx: None,
                        min_prefix_cost: i64::MAX / 4,
                    });
                    starting_at[i].push(nid);
                    ending_at[j].push(nid);
                }
                continue;
            }

            let max_end = (i + MAX_SHORTHAND_SPAN_BYTES).min(n);
            let mut beams: Vec<Vec<PrefixBeamState>> = vec![Vec::new(); (max_end - i) + 1];
            beams[0].push(PrefixBeamState {
                reading: String::new(),
                lo: 0,
                hi: total_buckets,
                u_lo: 0,
                u_hi: total_user,
                drop_cost: 0,
                last_vowel_group: 0,
            });

            // Utterance-initial omitted `'あ'` / `'お'` (`rgt` -> `ありがとう`, `nshs` -> `おねがいします`)
            if i == 0 && !matches!(bytes[0], b'a' | b'i' | b'u' | b'e' | b'o') {
                for init_v in ["あ", "お"] {
                    let m = self.narrow_prefix_range(0, total_buckets, init_v);
                    let u = narrow_user_prefix_range(&sorted_user, 0, total_user, init_v);
                    if m.is_some() || u.is_some() {
                        let (lo, hi) = m.map_or((0, 0), |(l, h, _)| (l, h));
                        let (u_lo, u_hi) = u.map_or((0, 0), |(l, h, _)| (l, h));
                        beams[0].push(PrefixBeamState {
                            reading: init_v.to_string(),
                            lo,
                            hi,
                            u_lo,
                            u_hi,
                            drop_cost: INIT_VOWEL_DROP_COST,
                            last_vowel_group: 0,
                        });
                    }
                }
            }

            let mut covered_single_byte = false;
            // Track `(end_rel, bucket_idx) -> min_drop_cost` and `(end_rel, user_idx) -> min_drop_cost`
            let mut best_bucket_at_rel: Vec<Vec<(usize, i32)>> =
                vec![Vec::new(); (max_end - i) + 1];
            let mut best_user_at_rel: Vec<Vec<(usize, i32)>> =
                vec![Vec::new(); (max_end - i) + 1];

            for rel in 0..(max_end - i) {
                let pos = i + rel;
                if !norm.is_char_boundary(pos) || !bytes[pos].is_ascii() {
                    break;
                }
                if beams[rel].is_empty() {
                    continue;
                }

                // Prune & dedup `beams[rel]` by `reading` keeping minimum `drop_cost`
                let mut cur_states = std::mem::take(&mut beams[rel]);
                cur_states.sort_unstable_by(|a, b| {
                    a.reading
                        .as_bytes()
                        .cmp(b.reading.as_bytes())
                        .then_with(|| a.drop_cost.cmp(&b.drop_cost))
                });
                cur_states.dedup_by(|a, b| a.reading == b.reading);
                let min_drop = cur_states.iter().map(|s| s.drop_cost).min().unwrap_or(0);
                cur_states.retain(|s| s.drop_cost - min_drop <= BEAM_COST_WINDOW);
                if cur_states.len() > SHORTHAND_BEAM_WIDTH {
                    cur_states.sort_unstable_by(|a, b| {
                        a.drop_cost
                            .cmp(&b.drop_cost)
                            .then_with(|| {
                                ((b.hi - b.lo) + (b.u_hi - b.u_lo) * 4)
                                    .cmp(&((a.hi - a.lo) + (a.u_hi - a.u_lo) * 4))
                            })
                    });
                    cur_states.truncate(SHORTHAND_BEAM_WIDTH);
                }

                // Expand optional long-vowel codas (`+ "う"` after o/ょ-group, `+ "い"` after e-group)
                let base_len = cur_states.len();
                for s_idx in 0..base_len {
                    let vg = cur_states[s_idx].last_vowel_group;
                    let coda = match vg {
                        1 => "う",
                        2 => "い",
                        _ => "",
                    };
                    if !coda.is_empty() {
                        let mut ext_reading =
                            String::with_capacity(cur_states[s_idx].reading.len() + 3);
                        ext_reading.push_str(&cur_states[s_idx].reading);
                        ext_reading.push_str(coda);
                        let ext_drop = cur_states[s_idx].drop_cost + CODA_DROP_COST;
                        let m = self.narrow_prefix_range(
                            cur_states[s_idx].lo,
                            cur_states[s_idx].hi,
                            &ext_reading,
                        );
                        let u = narrow_user_prefix_range(
                            &sorted_user,
                            cur_states[s_idx].u_lo,
                            cur_states[s_idx].u_hi,
                            &ext_reading,
                        );
                        if m.is_some() || u.is_some() {
                            if rel > 0 {
                                if let Some((_, _, Some(b_idx))) = m {
                                    record_min_bucket(&mut best_bucket_at_rel[rel], b_idx, ext_drop);
                                }
                                if let Some((_, _, Some((eu_lo, eu_hi)))) = u {
                                    for u_idx in eu_lo..eu_hi {
                                        record_min_bucket(&mut best_user_at_rel[rel], u_idx, ext_drop);
                                    }
                                }
                            }
                            let (lo, hi) = m.map_or((0, 0), |(l, h, _)| (l, h));
                            let (u_lo, u_hi) = u.map_or((0, 0), |(l, h, _)| (l, h));
                            cur_states.push(PrefixBeamState {
                                reading: ext_reading,
                                lo,
                                hi,
                                u_lo,
                                u_hi,
                                drop_cost: ext_drop,
                                last_vowel_group: 0,
                            });
                        }
                    }
                }

                // Precompute outgoing `(consumed_bytes, kana_piece, extra_drop_cost, vowel_group)` transitions at `pos`
                let transitions = shorthand_transitions_at(bytes, pos, max_end);

                for st in &cur_states {
                    for &(step_bytes, kana, step_drop, vg) in &transitions {
                        let next_rel = rel + step_bytes;
                        if next_rel > max_end - i {
                            continue;
                        }
                        let mut next_reading = String::with_capacity(st.reading.len() + kana.len());
                        next_reading.push_str(&st.reading);
                        next_reading.push_str(kana);
                        let next_drop = st.drop_cost + step_drop;

                        let m = self.narrow_prefix_range(st.lo, st.hi, &next_reading);
                        let u = narrow_user_prefix_range(
                            &sorted_user,
                            st.u_lo,
                            st.u_hi,
                            &next_reading,
                        );
                        if m.is_none() && u.is_none() {
                            continue;
                        }

                        let (lo, hi, m_exact) = m.unwrap_or((0, 0, None));
                        let (u_lo, u_hi, u_exact) = u.unwrap_or((0, 0, None));

                        if let Some(b_idx) = m_exact {
                            record_min_bucket(&mut best_bucket_at_rel[next_rel], b_idx, next_drop);
                        }
                        if let Some((eu_lo, eu_hi)) = u_exact {
                            for u_idx in eu_lo..eu_hi {
                                record_min_bucket(&mut best_user_at_rel[next_rel], u_idx, next_drop);
                            }
                        }

                        if vg != 0 {
                            let end_coda = if vg == 1 { "う" } else { "い" };
                            let mut coda_reading = String::with_capacity(next_reading.len() + 3);
                            coda_reading.push_str(&next_reading);
                            coda_reading.push_str(end_coda);
                            if lo < hi
                                && let Some((_, _, Some(coda_b_idx))) =
                                    self.narrow_prefix_range(lo, hi, &coda_reading)
                            {
                                record_min_bucket(
                                    &mut best_bucket_at_rel[next_rel],
                                    coda_b_idx,
                                    next_drop + CODA_DROP_COST,
                                );
                            }
                            if u_lo < u_hi
                                && let Some((_, _, Some((eu_lo, eu_hi)))) =
                                    narrow_user_prefix_range(&sorted_user, u_lo, u_hi, &coda_reading)
                            {
                                for u_idx in eu_lo..eu_hi {
                                    record_min_bucket(
                                        &mut best_user_at_rel[next_rel],
                                        u_idx,
                                        next_drop + CODA_DROP_COST,
                                    );
                                }
                            }
                        }

                        if next_rel < max_end - i {
                            beams[next_rel].push(PrefixBeamState {
                                reading: next_reading,
                                lo,
                                hi,
                                u_lo,
                                u_hi,
                                drop_cost: next_drop,
                                last_vowel_group: vg,
                            });
                        }
                    }
                }
            }

            // Materialize lattice nodes for all matched user dictionary spans
            for (next_rel, user_hits) in best_user_at_rel.into_iter().enumerate().skip(1) {
                if user_hits.is_empty() {
                    continue;
                }
                let j = i + next_rel;
                for (u_idx, drop_cost) in user_hits {
                    let ue = sorted_user[u_idx];
                    if !suppressed_set.is_empty()
                        && suppressed_set.contains(&(ue.reading.as_str(), ue.surface.as_str()))
                    {
                        continue;
                    }
                    let r_start = arena_readings.len();
                    arena_readings.push_str(&ue.reading);
                    let r_end = arena_readings.len();
                    let s_start = arena_surfaces.len();
                    arena_surfaces.push_str(&ue.surface);
                    let s_end = arena_surfaces.len();
                    let u_cost = -8_000i32 + (ue.priority.min(64) as i32) * 25 + drop_cost;
                    for &(lid, rid) in user_pos_to_mozc_ids(ue.pos, &ue.reading, self.num_pos) {
                        let nid = nodes.len();
                        nodes.push(ShNode {
                            start_byte: i,
                            lid,
                            rid,
                            word_cost: u_cost,
                            reading_start: r_start,
                            reading_end: r_end,
                            surface_start: s_start,
                            surface_end: s_end,
                            entry_idx: None,
                            min_prefix_cost: i64::MAX / 4,
                        });
                        starting_at[i].push(nid);
                        ending_at[j].push(nid);
                    }
                    if next_rel == 1 {
                        covered_single_byte = true;
                    }
                }
            }

            // Materialize lattice nodes for all matched `(next_rel, bucket_idx, min_drop_cost)`
            for (next_rel, bucket_hits) in best_bucket_at_rel.into_iter().enumerate().skip(1) {
                if bucket_hits.is_empty() {
                    continue;
                }
                let j = i + next_rel;
                for (b_idx, drop_cost) in bucket_hits {
                    let bucket = &self.buckets[b_idx];
                    let b_reading = self.bucket_reading(bucket);
                    let reading_chars = b_reading.chars().count();
                    let limit = if drop_cost == 0 {
                        MAX_EXACT_SHORTHAND_ENTRIES
                    } else {
                        MAX_DROPPED_SPAN_ENTRIES
                    };
                    let e_start = bucket.entry_start as usize;
                    let e_end = e_start + (bucket.entry_count as usize).min(limit);
                    if e_end <= e_start {
                        continue;
                    }

                    let r_start = arena_readings.len();
                    arena_readings.push_str(b_reading);
                    let r_end = arena_readings.len();

                    for (k, entry) in self.entries[e_start..e_end].iter().enumerate() {
                        if !suppressed_set.is_empty() {
                            let surf = self.entry_surface(entry, b_reading);
                            if suppressed_set.contains(&(b_reading, surf)) {
                                continue;
                            }
                        }
                        if drop_cost > 0
                            && reading_chars >= 2
                            && entry.cost > MAX_DROPPED_MULTI_ENTRY_COST
                            && k > 0
                        {
                            continue;
                        }
                        let mut extra_entry_penalty = 0i32;
                        if drop_cost > 0
                            && reading_chars == 1
                            && entry.surface_len != SURFACE_SAME_AS_READING
                        {
                            extra_entry_penalty = SINGLE_MORA_DROPPED_KANJI_PENALTY;
                        }

                        if next_rel == 1 {
                            covered_single_byte = true;
                        }

                        let nid = nodes.len();
                        nodes.push(ShNode {
                            start_byte: i,
                            lid: entry.lid,
                            rid: entry.rid,
                            word_cost: (entry.cost as i32) + drop_cost + extra_entry_penalty,
                            reading_start: r_start,
                            reading_end: r_end,
                            surface_start: 0,
                            surface_end: 0,
                            entry_idx: Some(e_start + k),
                            min_prefix_cost: i64::MAX / 4,
                        });
                        starting_at[i].push(nid);
                        ending_at[j].push(nid);
                    }
                }
            }

            // Direct 2-byte SKK / Google Japanese Input `z`-prefix symbol edge (`zh`/`zj`/`zk`/`zl`/`z-`/`z.`/`z,`/`z/`/`z[`/`z]`)
            // inside mixed shorthand clauses (`nhngzl` -> `日本語→`, `tkyozl` -> `東京→`)!
            if max_end - i >= 2
                && let Some(z_sym) =
                    crate::romaji_fallback::match_z_symbol(bytes[i] as char, bytes[i + 1] as char)
            {
                let r_start = arena_readings.len();
                arena_readings.push_str(z_sym);
                let r_end = arena_readings.len();
                let s_start = arena_surfaces.len();
                arena_surfaces.push_str(z_sym);
                let s_end = arena_surfaces.len();
                let nid = nodes.len();
                nodes.push(ShNode {
                    start_byte: i,
                    lid: 0,
                    rid: 0,
                    word_cost: SYMBOL_CHAR_COST,
                    reading_start: r_start,
                    reading_end: r_end,
                    surface_start: s_start,
                    surface_end: s_end,
                    entry_idx: None,
                    min_prefix_cost: i64::MAX / 4,
                });
                starting_at[i].push(nid);
                ending_at[i + 2].push(nid);
            }

            if !covered_single_byte {
                let ch_str = &raw_input[i..i + 1];
                let r_start = arena_readings.len();
                arena_readings.push_str(ch_str);
                let r_end = arena_readings.len();
                let s_start = arena_surfaces.len();
                arena_surfaces.push_str(ch_str);
                let s_end = arena_surfaces.len();
                let nid = nodes.len();
                nodes.push(ShNode {
                    start_byte: i,
                    lid: 0,
                    rid: 0,
                    word_cost: UNKNOWN_CHAR_COST,
                    reading_start: r_start,
                    reading_end: r_end,
                    surface_start: s_start,
                    surface_end: s_end,
                    entry_idx: None,
                    min_prefix_cost: i64::MAX / 4,
                });
                starting_at[i].push(nid);
                ending_at[i + 1].push(nid);
            }

            // Suppress unused constant warning inside scope by referencing local constants cleanly
            let _ = (VOWEL_DROP_COST, WA_PARTICLE_HA_PENALTY);
        }

        // Forward Viterbi DP over byte positions `0..n`
        for pos in 0..n {
            if ending_at[pos].is_empty() || starting_at[pos].is_empty() {
                continue;
            }
            for &next_id in &starting_at[pos] {
                let next_lid = nodes[next_id].lid;
                let w_cost = nodes[next_id].word_cost as i64;
                let mut best = i64::MAX / 4;
                for &prev_id in &ending_at[pos] {
                    let prev_cost = nodes[prev_id].min_prefix_cost;
                    if prev_cost >= i64::MAX / 8 {
                        continue;
                    }
                    let c_cost = if nodes[next_id].entry_idx.is_none()
                        && nodes[next_id].word_cost == SYMBOL_CHAR_COST
                    {
                        self.conn_cost(nodes[prev_id].rid, 0) as i64
                    } else if nodes[prev_id].entry_idx.is_none()
                        && nodes[prev_id].word_cost == SYMBOL_CHAR_COST
                    {
                        self.conn_cost(0, next_lid) as i64
                    } else {
                        self.conn_cost(nodes[prev_id].rid, next_lid) as i64
                    };
                    let cand = prev_cost + c_cost + w_cost;
                    if cand < best {
                        best = cand;
                    }
                }
                nodes[next_id].min_prefix_cost = best;
            }
        }

        // Backward A* N-best search from `pos == n`
        #[derive(Clone, Eq, PartialEq)]
        struct ShAStarState {
            f_cost: i64,
            g_suffix: i64,
            node_id: usize,
            tail_nodes: Vec<usize>,
        }

        impl Ord for ShAStarState {
            fn cmp(&self, other: &Self) -> Ordering {
                self.f_cost
                    .cmp(&other.f_cost)
                    .then_with(|| self.g_suffix.cmp(&other.g_suffix))
                    .then_with(|| self.node_id.cmp(&other.node_id))
            }
        }

        impl PartialOrd for ShAStarState {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                Some(self.cmp(other))
            }
        }

        let mut heap: BinaryHeap<Reverse<ShAStarState>> = BinaryHeap::new();
        for &last_id in &ending_at[n] {
            let prefix = nodes[last_id].min_prefix_cost;
            if prefix >= i64::MAX / 8 {
                continue;
            }
            let eos_conn = self.conn_cost(nodes[last_id].rid, 0) as i64;
            heap.push(Reverse(ShAStarState {
                f_cost: prefix + eos_conn,
                g_suffix: eos_conn,
                node_id: last_id,
                tail_nodes: vec![last_id],
            }));
        }

        let mut results: Vec<LatticePath> = Vec::with_capacity(max_candidates);
        let mut expansions = 0usize;

        while let Some(Reverse(state)) = heap.pop() {
            expansions += 1;
            if expansions > MAX_ASTAR_EXPANSIONS {
                break;
            }

            let cur = &nodes[state.node_id];
            if cur.start_byte == 0 {
                let mut full_surface = String::with_capacity(n * 3);
                let mut segments = Vec::with_capacity(state.tail_nodes.len());
                for &nid in state.tail_nodes.iter().rev() {
                    let nd = &nodes[nid];
                    let r_slice = &arena_readings[nd.reading_start..nd.reading_end];
                    let s_slice = if let Some(e_idx) = nd.entry_idx {
                        self.entry_surface(&self.entries[e_idx], r_slice)
                    } else {
                        &arena_surfaces[nd.surface_start..nd.surface_end]
                    };
                    full_surface.push_str(s_slice);
                    segments.push(LatticeSegment {
                        reading: r_slice.to_string(),
                        surface: s_slice.to_string(),
                    });
                }

                if !results.iter().any(|p| p.surface == full_surface) {
                    results.push(LatticePath {
                        surface: full_surface,
                        total_cost: state.f_cost,
                        segments,
                    });
                    if results.len() >= max_candidates {
                        break;
                    }
                }
                continue;
            }

            let g_including_cur = state.g_suffix + (cur.word_cost as i64);
            for &prev_id in &ending_at[cur.start_byte] {
                if prev_id == 0 {
                    continue;
                }
                let prev = &nodes[prev_id];
                if prev.min_prefix_cost >= i64::MAX / 8 {
                    continue;
                }
                let c_cost = if cur.entry_idx.is_none() && cur.word_cost == SYMBOL_CHAR_COST {
                    self.conn_cost(prev.rid, 0) as i64
                } else if prev.entry_idx.is_none() && prev.word_cost == SYMBOL_CHAR_COST {
                    self.conn_cost(0, cur.lid) as i64
                } else {
                    self.conn_cost(prev.rid, cur.lid) as i64
                };
                let next_g = g_including_cur + c_cost;
                let next_f = prev.min_prefix_cost + next_g;
                let mut next_tail = Vec::with_capacity(state.tail_nodes.len() + 1);
                next_tail.extend_from_slice(&state.tail_nodes);
                next_tail.push(prev_id);
                heap.push(Reverse(ShAStarState {
                    f_cost: next_f,
                    g_suffix: next_g,
                    node_id: prev_id,
                    tail_nodes: next_tail,
                }));
            }
        }

        results
    }
}

struct TokenPosInfo {
    reading: String,
    lid: u16,
    rid: u16,
    is_user: bool,
}

#[inline]
fn is_mozc_dependent_pos(lid: u16) -> bool {
    matches!(lid, 29..=48 | 70..=485 | 1936..=2042 | 2592 | 2594 | 2595)
}

#[inline]
fn is_mozc_prefix_pos(rid: u16) -> bool {
    matches!(rid, 2596..=2642)
}

type UserPrefixRange = (usize, usize, Option<(usize, usize)>);

fn narrow_user_prefix_range(
    sorted_user: &[&ExpandedUserSpan],
    parent_lo: usize,
    parent_hi: usize,
    prefix: &str,
) -> Option<UserPrefixRange> {
    if parent_lo >= parent_hi || prefix.is_empty() {
        return None;
    }
    let sub = &sorted_user[parent_lo..parent_hi];
    let rel_lo = sub.partition_point(|s| s.reading.as_str() < prefix);
    let lo = parent_lo + rel_lo;
    if lo >= parent_hi || !sorted_user[lo].reading.starts_with(prefix) {
        return None;
    }
    let tail = &sorted_user[lo..parent_hi];
    let rel_hi = tail.partition_point(|s| s.reading.starts_with(prefix));
    let hi = lo + rel_hi;
    let exact = if sorted_user[lo].reading == prefix {
        let eq_len = sorted_user[lo..hi].partition_point(|s| s.reading == prefix);
        Some((lo, lo + eq_len))
    } else {
        None
    };
    Some((lo, hi, exact))
}

fn user_pos_to_mozc_ids(pos: UserPos, reading: &str, num_pos: usize) -> &'static [(u16, u16)] {
    if num_pos <= (MOZC_POS_ADJ_I_CONT as usize) {
        return &[(0, 0)];
    }
    let last = reading.chars().last().unwrap_or('\0');
    match pos {
        UserPos::Noun => &[
            (MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL),
            (MOZC_POS_NOUN_SAHEN, MOZC_POS_NOUN_SAHEN),
        ],
        UserPos::ProperNoun => &[(MOZC_POS_NOUN_PROPER, MOZC_POS_NOUN_PROPER)],
        UserPos::SahenNoun => &[(MOZC_POS_NOUN_SAHEN, MOZC_POS_NOUN_SAHEN)],
        UserPos::Adverb => &[(MOZC_POS_ADVERB, MOZC_POS_ADVERB)],
        UserPos::AdjectiveNa => &[(MOZC_POS_ADJ_NA, MOZC_POS_ADJ_NA)],
        UserPos::VerbGodanKa => match last {
            'か' => &[(MOZC_POS_GODAN_KA_IMPF, MOZC_POS_GODAN_KA_IMPF)],
            'き' => &[(MOZC_POS_GODAN_KA_CONT, MOZC_POS_GODAN_KA_CONT)],
            'く' => &[(MOZC_POS_GODAN_KA_BASE, MOZC_POS_GODAN_KA_BASE)],
            'け' => &[(MOZC_POS_GODAN_KA_HYP, MOZC_POS_GODAN_KA_HYP)],
            'こ' => &[(MOZC_POS_GODAN_KA_VOL, MOZC_POS_GODAN_KA_VOL)],
            'い' => &[(MOZC_POS_GODAN_KA_ONBIN, MOZC_POS_GODAN_KA_ONBIN)],
            _ => &[(MOZC_POS_GODAN_KA_BASE, MOZC_POS_GODAN_KA_BASE)],
        },
        UserPos::VerbGodanGa
        | UserPos::VerbGodanSa
        | UserPos::VerbGodanTa
        | UserPos::VerbGodanNa
        | UserPos::VerbGodanBa
        | UserPos::VerbGodanMa
        | UserPos::VerbGodanRa => match last {
            'が' | 'さ' | 'た' | 'な' | 'ば' | 'ま' | 'ら' => {
                &[(MOZC_POS_GODAN_IMPF, MOZC_POS_GODAN_IMPF)]
            }
            'ぎ' | 'し' | 'ち' | 'に' | 'び' | 'み' | 'り' => {
                &[(MOZC_POS_GODAN_CONT, MOZC_POS_GODAN_CONT)]
            }
            'ぐ' | 'す' | 'つ' | 'ぬ' | 'ぶ' | 'む' | 'る' => {
                &[(MOZC_POS_GODAN_BASE, MOZC_POS_GODAN_BASE)]
            }
            'げ' | 'せ' | 'て' | 'ね' | 'べ' | 'め' | 'れ' => &[
                (MOZC_POS_GODAN_HYP, MOZC_POS_GODAN_HYP),
                (MOZC_POS_GODAN_IMP, MOZC_POS_GODAN_IMP),
            ],
            'ご' | 'そ' | 'と' | 'の' | 'ぼ' | 'も' | 'ろ' => {
                &[(MOZC_POS_GODAN_VOL, MOZC_POS_GODAN_VOL)]
            }
            'い' | 'っ' | 'ん' => &[(MOZC_POS_GODAN_ONBIN, MOZC_POS_GODAN_ONBIN)],
            _ => &[(MOZC_POS_GODAN_BASE, MOZC_POS_GODAN_BASE)],
        },
        UserPos::VerbGodanWa => match last {
            'わ' => &[(MOZC_POS_GODAN_WA_IMPF, MOZC_POS_GODAN_WA_IMPF)],
            'い' => &[(MOZC_POS_GODAN_WA_CONT, MOZC_POS_GODAN_WA_CONT)],
            'う' => &[(MOZC_POS_GODAN_WA_BASE, MOZC_POS_GODAN_WA_BASE)],
            'え' => &[(MOZC_POS_GODAN_WA_HYP, MOZC_POS_GODAN_WA_HYP)],
            'お' => &[(MOZC_POS_GODAN_WA_VOL, MOZC_POS_GODAN_WA_VOL)],
            'っ' => &[(MOZC_POS_GODAN_WA_ONBIN, MOZC_POS_GODAN_WA_ONBIN)],
            _ => &[(MOZC_POS_GODAN_WA_BASE, MOZC_POS_GODAN_WA_BASE)],
        },
        UserPos::VerbIchidan => match last {
            'る' => &[(MOZC_POS_ICHIDAN_BASE, MOZC_POS_ICHIDAN_BASE)],
            'た' => &[(MOZC_POS_AUX_TA, MOZC_POS_AUX_TA)],
            'て' => &[(MOZC_POS_PARTICLE_TE, MOZC_POS_PARTICLE_TE)],
            'よ' => &[(MOZC_POS_ICHIDAN_VOL, MOZC_POS_ICHIDAN_VOL)],
            'れ' => &[(MOZC_POS_ICHIDAN_HYP, MOZC_POS_ICHIDAN_HYP)],
            'ろ' => &[(MOZC_POS_ICHIDAN_IMP, MOZC_POS_ICHIDAN_IMP)],
            _ => &[(MOZC_POS_ICHIDAN_STEM, MOZC_POS_ICHIDAN_STEM)],
        },
        UserPos::AdjectiveI => {
            if reading.ends_with("かっ") {
                &[(MOZC_POS_ADJ_I_PAST, MOZC_POS_ADJ_I_PAST)]
            } else if reading.ends_with("かろ") {
                &[(MOZC_POS_ADJ_I_VOL, MOZC_POS_ADJ_I_VOL)]
            } else if reading.ends_with("けれ") || last == 'け' {
                &[(MOZC_POS_ADJ_I_HYP, MOZC_POS_ADJ_I_HYP)]
            } else if last == 'い' {
                &[(MOZC_POS_ADJ_I_BASE, MOZC_POS_ADJ_I_BASE)]
            } else if last == 'く' {
                &[(MOZC_POS_ADJ_I_CONT, MOZC_POS_ADJ_I_CONT)]
            } else if last == 'か' {
                &[(MOZC_POS_ADJ_I_IMPF, MOZC_POS_ADJ_I_IMPF)]
            } else if last == 'さ' {
                &[(MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL)]
            } else {
                &[(MOZC_POS_ADJ_I_BASE, MOZC_POS_ADJ_I_BASE)]
            }
        }
        UserPos::Suppression => &[(MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL)],
    }
}

#[inline]
fn is_passthrough_symbol_char(ch: char) -> bool {
    matches!(
        ch,
        '←' | '↓'
            | '↑'
            | '→'
            | '⇒'
            | '⇐'
            | '⇑'
            | '⇓'
            | '↔'
            | '⇔'
            | '『'
            | '』'
            | '「'
            | '」'
            | '‥'
            | '…'
            | '・'
            | '〜'
            | '～'
    )
}

#[inline]
fn record_min_bucket(list: &mut Vec<(usize, i32)>, bucket_idx: usize, drop_cost: i32) {
    if let Some(existing) = list.iter_mut().find(|(b, _)| *b == bucket_idx) {
        if drop_cost < existing.1 {
            existing.1 = drop_cost;
        }
    } else {
        list.push((bucket_idx, drop_cost));
    }
}

#[inline]
fn kana_vowel_group(kana: &str) -> u8 {
    if let Some(last) = kana.chars().last() {
        match last {
            'お' | 'こ' | 'ご' | 'そ' | 'ぞ' | 'と' | 'ど' | 'の' | 'ほ' | 'ぼ' | 'ぽ' | 'も'
            | 'よ' | 'ろ' | 'ょ' => 1,
            'え' | 'け' | 'げ' | 'せ' | 'ぜ' | 'て' | 'で' | 'ね' | 'へ' | 'べ' | 'ぺ' | 'め'
            | 'れ' | 'ぇ' => 2,
            _ => 0,
        }
    } else {
        0
    }
}

/// Enumerates `(consumed_bytes, kana, drop_cost, vowel_group)` transitions from `bytes[pos..max_end]`.
///
/// - When explicit Romaji vowels follow a consonant (`an`, `ni`, `wa`, `kyo`, `shi`), emits zero-penalty
///   exact Romaji transitions (plus `"wa" -> "は"` greeting/particle tolerance at `+250`).
/// - When a consonant is NOT followed by an explicit vowel (or is followed by another consonant / EOS),
///   expands its 5-vowel kana row (`VOWEL_DROP_COST = 420`) as well as syllabic `'ん'` / geminate `'っ'`!
fn shorthand_transitions_at(
    bytes: &[u8],
    pos: usize,
    max_end: usize,
) -> Vec<(usize, &'static str, i32, u8)> {
    const VOWEL_DROP: i32 = 420;
    const WA_TO_HA_COST: i32 = 250;

    let rem = max_end - pos;
    let b0 = bytes[pos];
    let b1 = if rem >= 2 { bytes[pos + 1] } else { 0 };
    let b2 = if rem >= 3 { bytes[pos + 2] } else { 0 };
    let mut out: Vec<(usize, &'static str, i32, u8)> = Vec::with_capacity(8);

    let is_v = |b: u8| matches!(b, b'a' | b'i' | b'u' | b'e' | b'o');

    // 1. Single-byte explicit vowels & punctuation (`0` drop penalty)
    let single_exact = match b0 {
        b'a' => Some("あ"),
        b'i' => Some("い"),
        b'u' => Some("う"),
        b'e' => Some("え"),
        b'o' => Some("お"),
        b'-' => Some("ー"),
        b'.' => Some("。"),
        b',' => Some("、"),
        b'?' => Some("？"),
        b'!' => Some("！"),
        b'[' => Some("「"),
        b']' => Some("」"),
        b'/' => Some("・"),
        _ => None,
    };
    if let Some(k) = single_exact {
        out.push((1, k, 0, kana_vowel_group(k)));
        return out;
    }

    if !b0.is_ascii_lowercase() {
        return out;
    }

    // 2. Explicit 3-byte Hepburn/Kunrei Romaji syllables (`sha`, `chi`, `tsu`, `kyo`, `xtu`, ...)
    if rem >= 3 && is_v(b2) {
        let exact3 = match (b0, b1, b2) {
            (b's', b'h', b'a') | (b's', b'y', b'a') => Some("しゃ"),
            (b's', b'h', b'i') => Some("し"),
            (b's', b'h', b'u') | (b's', b'y', b'u') => Some("しゅ"),
            (b's', b'h', b'e') | (b's', b'y', b'e') => Some("しぇ"),
            (b's', b'h', b'o') | (b's', b'y', b'o') => Some("しょ"),
            (b'c', b'h', b'a') | (b't', b'y', b'a') | (b'c', b'y', b'a') => Some("ちゃ"),
            (b'c', b'h', b'i') => Some("ち"),
            (b'c', b'h', b'u') | (b't', b'y', b'u') | (b'c', b'y', b'u') => Some("ちゅ"),
            (b'c', b'h', b'e') | (b't', b'y', b'e') | (b'c', b'y', b'e') => Some("ちぇ"),
            (b'c', b'h', b'o') | (b't', b'y', b'o') | (b'c', b'y', b'o') => Some("ちょ"),
            (b't', b's', b'u') => Some("つ"),
            (b'k', b'y', b'a') => Some("きゃ"),
            (b'k', b'y', b'u') => Some("きゅ"),
            (b'k', b'y', b'o') => Some("きょ"),
            (b'g', b'y', b'a') => Some("ぎゃ"),
            (b'g', b'y', b'u') => Some("ぎゅ"),
            (b'g', b'y', b'o') => Some("ぎょ"),
            (b'n', b'y', b'a') => Some("にゃ"),
            (b'n', b'y', b'u') => Some("にゅ"),
            (b'n', b'y', b'o') => Some("にょ"),
            (b'h', b'y', b'a') => Some("ひゃ"),
            (b'h', b'y', b'u') => Some("ひゅ"),
            (b'h', b'y', b'o') => Some("ひょ"),
            (b'b', b'y', b'a') => Some("びゃ"),
            (b'b', b'y', b'u') => Some("びゅ"),
            (b'b', b'y', b'o') => Some("びょ"),
            (b'p', b'y', b'a') => Some("ぴゃ"),
            (b'p', b'y', b'u') => Some("ぴゅ"),
            (b'p', b'y', b'o') => Some("ぴょ"),
            (b'm', b'y', b'a') => Some("みゃ"),
            (b'm', b'y', b'u') => Some("みゅ"),
            (b'm', b'y', b'o') => Some("みょ"),
            (b'r', b'y', b'a') => Some("りゃ"),
            (b'r', b'y', b'u') => Some("りゅ"),
            (b'r', b'y', b'o') => Some("りょ"),
            (b'j', b'y', b'a') | (b'z', b'y', b'a') => Some("じゃ"),
            (b'j', b'y', b'u') | (b'z', b'y', b'u') => Some("じゅ"),
            (b'j', b'y', b'o') | (b'z', b'y', b'o') => Some("じょ"),
            (b'x', b't', b'u') | (b'l', b't', b'u') => Some("っ"),
            _ => None,
        };
        if let Some(k) = exact3 {
            out.push((3, k, 0, kana_vowel_group(k)));
            return out;
        }
    }

    // 2.5. Explicit `'xn'` -> `'ん'` (`0` penalty, consumes 2 bytes cleanly before any vowel/consonant)
    if rem >= 2 && b0 == b'x' && b1 == b'n' {
        out.push((2, "ん", 0, 0));
        return out;
    }

    // 3. Explicit 2-byte CV Romaji syllables (`ka`..`wo`)
    if rem >= 2 && is_v(b1) {
        let exact2 = match (b0, b1) {
            (b'k', b'a') | (b'c', b'a') => Some("か"),
            (b'k', b'i') => Some("き"),
            (b'k', b'u') | (b'c', b'u') | (b'q', b'u') => Some("く"),
            (b'k', b'e') => Some("け"),
            (b'k', b'o') | (b'c', b'o') => Some("こ"),
            (b'g', b'a') => Some("が"),
            (b'g', b'i') => Some("ぎ"),
            (b'g', b'u') => Some("ぐ"),
            (b'g', b'e') => Some("げ"),
            (b'g', b'o') => Some("ご"),
            (b's', b'a') => Some("さ"),
            (b's', b'i') | (b'c', b'i') => Some("し"),
            (b's', b'u') => Some("す"),
            (b's', b'e') | (b'c', b'e') => Some("せ"),
            (b's', b'o') => Some("そ"),
            (b'z', b'a') => Some("ざ"),
            (b'z', b'i') | (b'j', b'i') => Some("じ"),
            (b'z', b'u') => Some("ず"),
            (b'z', b'e') => Some("ぜ"),
            (b'z', b'o') => Some("ぞ"),
            (b'j', b'a') => Some("じゃ"),
            (b'j', b'u') => Some("じゅ"),
            (b'j', b'e') => Some("じぇ"),
            (b'j', b'o') => Some("じょ"),
            (b't', b'a') => Some("た"),
            (b't', b'i') => Some("ち"),
            (b't', b'u') => Some("つ"),
            (b't', b'e') => Some("て"),
            (b't', b'o') => Some("と"),
            (b'd', b'a') => Some("だ"),
            (b'd', b'i') => Some("ぢ"),
            (b'd', b'u') => Some("づ"),
            (b'd', b'e') => Some("で"),
            (b'd', b'o') => Some("ど"),
            (b'n', b'a') => Some("な"),
            (b'n', b'i') => Some("に"),
            (b'n', b'u') => Some("ぬ"),
            (b'n', b'e') => Some("ね"),
            (b'n', b'o') => Some("の"),
            (b'h', b'a') => Some("は"),
            (b'h', b'i') => Some("ひ"),
            (b'h', b'u') | (b'f', b'u') => Some("ふ"),
            (b'h', b'e') => Some("へ"),
            (b'h', b'o') => Some("ほ"),
            (b'f', b'a') => Some("ふぁ"),
            (b'f', b'i') => Some("ふぃ"),
            (b'f', b'e') => Some("ふぇ"),
            (b'f', b'o') => Some("ふぉ"),
            (b'b', b'a') => Some("ば"),
            (b'b', b'i') => Some("び"),
            (b'b', b'u') => Some("ぶ"),
            (b'b', b'e') => Some("べ"),
            (b'b', b'o') => Some("ぼ"),
            (b'p', b'a') => Some("ぱ"),
            (b'p', b'i') => Some("ぴ"),
            (b'p', b'u') => Some("ぷ"),
            (b'p', b'e') => Some("ぺ"),
            (b'p', b'o') => Some("ぽ"),
            (b'm', b'a') => Some("ま"),
            (b'm', b'i') => Some("み"),
            (b'm', b'u') => Some("む"),
            (b'm', b'e') => Some("め"),
            (b'm', b'o') => Some("も"),
            (b'y', b'a') => Some("や"),
            (b'y', b'u') => Some("ゆ"),
            (b'y', b'o') => Some("よ"),
            (b'r', b'a') => Some("ら"),
            (b'r', b'i') => Some("り"),
            (b'r', b'u') => Some("る"),
            (b'r', b'e') => Some("れ"),
            (b'r', b'o') => Some("ろ"),
            (b'w', b'a') => Some("わ"),
            (b'w', b'i') => Some("うぃ"),
            (b'w', b'e') => Some("うぇ"),
            (b'w', b'o') => Some("を"),
            (b'v', b'u') => Some("ゔ"),
            _ => None,
        };
        if let Some(k) = exact2 {
            out.push((2, k, 0, kana_vowel_group(k)));
            if b0 == b'w' && b1 == b'a' {
                // Allow colloquial `"wa"` for `"は"` (`knnchwa` -> `こんにちは`, `watashiwa` -> `わたしは`)
                out.push((2, "は", WA_TO_HA_COST, 0));
            }
            // Do NOT return early here! In partial vowel-omission shorthand (`anmrsgkhni` where
            // `"ni"` means `"な"+"い"`, or `"ki"` meaning `"か"+"い"`, `"si"` meaning `"さ"+"い"`),
            // `b0` can ALSO have dropped its own vowel before an explicit independent vowel `b1`!
            // With `0` penalty on `exact2` vs `+420` `VOWEL_DROP` on the 1-byte consonant row,
            // exact `"に"` always wins unless `"に"` fails to match (`"ない"` in `anmrsgkhni`)!
        }
    }

    // 4. `'n'` before non-vowel/non-`y` (or at end of span):
    //    Can be syllabic `'ん'` (`0` penalty, as in `anmr` -> `あんまり` or `knnchwa` -> `こんにちわ`/`こんにちは`)
    //    AND can ALSO be a vowel-dropped `な..の` (`VOWEL_DROP`, as in `nhng` -> `にほんご` or `anmrsgkhn` -> `...ない`)!
    if b0 == b'n' {
        if b1 == b'\'' {
            out.push((2, "ん", 0, 0));
            return out;
        }
        if b1 == b'n' {
            // `"nn"` can ALWAYS be explicit single `'ん'` (`2` bytes, `0` cost, e.g. `rennai` -> `れんあい`,
            // `nna` -> `んあ`) AND in shorthand (`knnchwa`) can also be `'ん'` (`1` byte) + `な..の`!
            out.push((2, "ん", 0, 0));
        }
        out.push((1, "ん", 0, 0));
    }

    // 5. Geminate double consonant (`kk`, `ss`, `tt`, `pp`, `gg`, `dd`, `bb`, `tch`) -> `'っ'` (`0` penalty)
    if b0 != b'n' && rem >= 2 && (b1 == b0 || (b0 == b't' && b1 == b'c' && b2 == b'h')) {
        out.push((1, "っ", 0, 0));
    }

    // 6. Vowel-dropped 2-consonant digraphs (`sh`, `ch`, `ts`, `ky`, `gy`, `ny`, `hy`, `by`, `py`, `my`, `ry`, `jy`, `zy`)
    //    when NOT already followed by an explicit vowel (`knnchwa` -> `ch` -> `ち`!)
    if rem >= 2 && !is_v(b2) {
        let digraph_row: &[&'static str] = match (b0, b1) {
            (b's', b'h') | (b's', b'y') => &["し", "しゃ", "しゅ", "しょ", "しぇ"],
            (b'c', b'h') | (b't', b'y') => &["ち", "ちゃ", "ちゅ", "ちょ", "ちぇ"],
            (b't', b's') => &["つ"],
            (b'k', b'y') => &["きゃ", "きゅ", "きょ"],
            (b'g', b'y') => &["ぎゃ", "ぎゅ", "ぎょ"],
            (b'n', b'y') => &["にゃ", "にゅ", "にょ"],
            (b'h', b'y') => &["ひゃ", "ひゅ", "ひょ"],
            (b'b', b'y') => &["びゃ", "びゅ", "びょ"],
            (b'p', b'y') => &["ぴゃ", "ぴゅ", "ぴょ"],
            (b'm', b'y') => &["みゃ", "みゅ", "みょ"],
            (b'r', b'y') => &["りゃ", "りゅ", "りょ"],
            (b'j', b'y') | (b'z', b'y') => &["じゃ", "じゅ", "じょ"],
            _ => &[],
        };
        for &k in digraph_row {
            out.push((2, k, VOWEL_DROP, kana_vowel_group(k)));
        }
    }

    // 7. Vowel-dropped single consonant -> 5-vowel kana row (`VOWEL_DROP = 420`)
    let row: &[&'static str] = match b0 {
        b'k' | b'c' => &["か", "き", "く", "け", "こ"],
        b'g' => &["が", "ぎ", "ぐ", "げ", "ご"],
        b's' => &["さ", "し", "す", "せ", "そ"],
        b'z' => &["ざ", "じ", "ず", "ぜ", "ぞ"],
        b'j' => &["じ", "じゃ", "じゅ", "じょ"],
        b't' => &["た", "ち", "つ", "て", "と", "っ"],
        b'd' => &["だ", "で", "ど", "ぢ", "づ"],
        b'n' => &["な", "に", "ぬ", "ね", "の"],
        b'h' => &["は", "ひ", "ふ", "へ", "ほ"],
        b'f' => &["ふ", "ふぁ", "ふぃ", "ふぇ", "ふぉ"],
        b'b' => &["ば", "び", "ぶ", "べ", "ぼ"],
        b'p' => &["ぱ", "ぴ", "ぷ", "ぺ", "ぽ"],
        b'm' => &["ま", "み", "む", "め", "も"],
        b'y' => &["や", "ゆ", "よ"],
        b'r' | b'l' => &["ら", "り", "る", "れ", "ろ"],
        b'w' => &["わ", "を"],
        b'v' => &["ゔ"],
        _ => &[],
    };
    for &k in row {
        out.push((1, k, VOWEL_DROP, kana_vowel_group(k)));
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viterbi_lattice_multi_clause_exact_reading_and_double_sokuon_bridge() {
        // Mini 5-POS grammar:
        // 0 = BOS/EOS, 1 = Verb-Ta-Stem (`言っ`/`行っ`), 2 = Aux-Ta (`た`), 3 = Noun (`精度`/`制度`), 4 = Particle-Ga + Adj (`が`/`悪い`)
        let num_pos = 5;
        let mut conn = vec![2000i16; num_pos * num_pos];
        let set_conn = |m: &mut [i16], r: usize, l: usize, c: i16| m[r * num_pos + l] = c;
        set_conn(&mut conn, 0, 1, 100); // BOS -> Verb
        set_conn(&mut conn, 1, 2, 50); // Verb (`言っ`) -> `た`
        set_conn(&mut conn, 2, 3, 200); // `た` -> Noun
        set_conn(&mut conn, 0, 3, 100); // BOS -> Noun
        set_conn(&mut conn, 3, 4, 80); // Noun -> `が悪い`
        set_conn(&mut conn, 4, 0, 50); // `が悪い` -> EOS
        set_conn(&mut conn, 2, 0, 50); // `た` -> EOS

        let dict = MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("いっ", 1, 1, 100, "言っ"),
                ("いっ", 1, 1, 150, "行っ"),
                ("た", 2, 2, 50, "た"),
                ("せいど", 3, 3, 300, "制度"),
                ("せいど", 3, 3, 340, "精度"),
                ("がわるい", 4, 4, 200, "が悪い"),
                ("って", 4, 4, 0, "って"),
            ],
        );

        let paths = dict.convert_nbest("いったせいどがわるい", 4);
        assert!(paths.len() >= 2);
        assert_eq!(paths[0].surface, "言った制度が悪い");
        assert_eq!(paths[1].surface, "言った精度が悪い");

        // Accidental triple-t (`ittta` -> `いっった`) bridges across redundant `っ`!
        let sokuon_paths = dict.convert_nbest("いっった", 2);
        assert_eq!(sokuon_paths[0].surface, "言っった");

        // Colloquial `tte` -> `って`
        let tte_paths = dict.convert_nbest("って", 2);
        assert_eq!(tte_paths[0].surface, "って");
    }

    #[test]
    fn shorthand_consonant_subsequence_lattice_expands_partial_and_full_vowel_omission() {
        // Grammar: 0 = BOS/EOS, 1 = Adverb (`あんまり`), 2 = Adj-Ku (`すごく`), 3 = Particle (`は`/`が`/`に`),
        //          4 = Aux-Neg (`ない`), 5 = Noun (`日本語`/`東京`/`精度`), 6 = Interjection (`ありがとう`/`こんにちは`)
        let num_pos = 7;
        let mut conn = vec![2400i16; num_pos * num_pos];
        let set_conn = |m: &mut [i16], r: usize, l: usize, c: i16| m[r * num_pos + l] = c;
        set_conn(&mut conn, 0, 1, 80); // BOS -> あんまり
        set_conn(&mut conn, 1, 2, 80); // あんまり -> すごく
        set_conn(&mut conn, 2, 3, 60); // すごく -> は
        set_conn(&mut conn, 3, 4, 60); // は -> ない
        set_conn(&mut conn, 4, 0, 60); // ない -> EOS
        set_conn(&mut conn, 0, 5, 80); // BOS -> Noun
        set_conn(&mut conn, 5, 0, 80); // Noun -> EOS
        set_conn(&mut conn, 0, 6, 60); // BOS -> Greeting
        set_conn(&mut conn, 6, 0, 60); // Greeting -> EOS

        let dict = MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("あんまり", 1, 1, 250, "あんまり"),
                ("すごく", 2, 2, 200, "すごく"),
                ("すごく", 2, 2, 360, "凄く"),
                ("は", 3, 3, 0, "は"),
                ("は", 5, 5, 500, "刃"),
                ("ない", 4, 4, 0, "ない"),
                ("にほんご", 5, 5, 300, "日本語"),
                ("とうきょう", 5, 5, 100, "東京"),
                ("ありがとう", 6, 6, 150, "ありがとう"),
                ("こんにちは", 6, 6, 180, "こんにちは"),
                ("こんにちわ", 6, 6, 950, "こんにちわ"),
            ],
        );

        let anmr = dict.convert_shorthand_nbest("anmrsgkhni", 4);
        assert!(!anmr.is_empty());
        assert_eq!(anmr[0].surface, "あんまりすごくはない");

        let nhng = dict.convert_shorthand_nbest("nhng", 3);
        assert_eq!(nhng[0].surface, "日本語");

        let rgt = dict.convert_shorthand_nbest("rgt", 3);
        assert_eq!(rgt[0].surface, "ありがとう");

        let tkyo = dict.convert_shorthand_nbest("tkyo", 3);
        assert_eq!(tkyo[0].surface, "東京");

        let knnchwa = dict.convert_shorthand_nbest("knnchwa", 3);
        assert_eq!(knnchwa[0].surface, "こんにちは");
    }

    #[test]
    fn exact_reading_candidates_expands_over_100_kanji_in_cost_order() {
        let num_pos = 2;
        let conn = vec![0i16; num_pos * num_pos];
        let surfaces: Vec<String> = (0..130).map(|i| format!("漢{i}")).collect();
        let rows: Vec<(&str, u16, u16, i16, &str)> = surfaces
            .iter()
            .enumerate()
            .map(|(i, s)| ("かん", 1, 1, (i as i16) * 10, s.as_str()))
            .collect();
        let dict = MozcLatticeDict::from_in_memory(num_pos, conn, rows);

        let exact = dict.exact_reading_candidates("かん", 128);
        assert_eq!(exact.len(), 128);
        assert_eq!(exact[0], "漢0");
        assert_eq!(exact[99], "漢99");
        assert_eq!(exact[127], "漢127");

        // Full-span A* conversion also supports up to MAX_FULL_SPAN_ENTRIES (128)
        let nbest = dict.convert_nbest("かん", 110);
        assert!(nbest.len() >= 100);
        assert_eq!(nbest[0].surface, "漢0");
    }

    #[test]
    fn extended_convert_honors_user_conjugations_and_suppressions() {
        let num_pos = 2;
        let conn = vec![0i16; num_pos * num_pos];
        let dict = MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("さいとう", 1, 1, 100, "斎藤"),
                ("さいとう", 1, 1, 200, "斉藤"),
                ("ぐぐる", 1, 1, 500, "愚繰る"),
                ("を", 1, 1, 50, "を"),
            ],
        );

        let mut lex = crate::user_lexicon::UserLexicon::new();
        lex.add_entry("gugu", "ぐぐ", "ググ", UserPos::VerbGodanRa, "");
        lex.add_entry("saito", "さいとう", "斎藤", UserPos::Suppression, "");

        let expanded = lex.expanded_spans();
        let suppressed = lex.suppressed_pairs();

        let g_paths = dict.convert_nbest_extended("ぐぐる", 4, &expanded, &suppressed);
        assert_eq!(g_paths[0].surface, "ググる");

        let s_paths = dict.convert_nbest_extended("さいとう", 4, &expanded, &suppressed);
        assert!(!s_paths.iter().any(|p| p.surface == "斎藤"));
        assert_eq!(s_paths[0].surface, "斉藤");
    }

    #[test]
    fn shorthand_with_user_spans_matches_custom_word_absent_from_mozc() {
        let num_pos = 2;
        let conn = vec![0i16; num_pos * num_pos];
        let dict = MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![("にほんご", 1, 1, 100, "日本語")],
        );

        let mut lex = crate::user_lexicon::UserLexicon::new();
        lex.add_entry("gugu", "ぐぐ", "ググ", UserPos::VerbGodanRa, "");
        lex.add_entry("hfc", "はふかと", "HalfcutIME", UserPos::ProperNoun, "");
        lex.add_entry("nhng", "にほんご", "日本語", UserPos::Suppression, "");
        let expanded = lex.expanded_spans();
        let suppressed = lex.suppressed_pairs();

        let custom = dict.convert_shorthand_nbest_with_user("hfkt", 3, &expanded, &suppressed);
        assert!(!custom.is_empty());
        assert_eq!(custom[0].surface, "HalfcutIME");

        let verb = dict.convert_shorthand_nbest_with_user("ggr", 8, &expanded, &suppressed);
        assert!(verb.iter().any(|p| p.surface == "ググる"));
        let verb_exact = dict.convert_shorthand_nbest_with_user("ggru", 3, &expanded, &suppressed);
        assert_eq!(verb_exact[0].surface, "ググる");

        let supp = dict.convert_shorthand_nbest_with_user("nhng", 3, &expanded, &suppressed);
        assert!(!supp.iter().any(|p| p.surface == "日本語"));
    }

    #[test]
    fn prefix_candidates_reverse_lookup_and_bunsetsu_segmentation() {
        let num_pos = 2650;
        let mut conn = vec![500i16; num_pos * num_pos];
        let set_conn = |m: &mut [i16], r: usize, l: usize, c: i16| m[r * num_pos + l] = c;
        set_conn(&mut conn, 0, MOZC_POS_NOUN_GENERAL as usize, 50);
        set_conn(&mut conn, 0, 2597, 50); // prefix `お`
        set_conn(&mut conn, 2597, MOZC_POS_NOUN_GENERAL as usize, 20);
        set_conn(&mut conn, MOZC_POS_NOUN_GENERAL as usize, 283, 20); // `は`
        set_conn(&mut conn, 283, MOZC_POS_NOUN_GENERAL as usize, 50);
        set_conn(&mut conn, MOZC_POS_NOUN_GENERAL as usize, 172, 20); // `です`
        set_conn(&mut conn, 172, 0, 20);

        let dict = MozcLatticeDict::from_in_memory(
            num_pos,
            conn,
            vec![
                ("おつかれ", MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL, 400, "お疲れ"),
                ("おつかれさま", MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL, 100, "お疲れ様"),
                ("おつかい", MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL, 800, "お使い"),
                ("きょう", MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL, 100, "今日"),
                ("は", 283, 283, 10, "は"),
                ("お", 2597, 2597, 10, "お"),
                ("てんき", MOZC_POS_NOUN_GENERAL, MOZC_POS_NOUN_GENERAL, 100, "天気"),
                ("です", 172, 172, 10, "です"),
                ("さいとう", MOZC_POS_NOUN_PROPER, MOZC_POS_NOUN_PROPER, 300, "斎藤"),
                ("さいとう", MOZC_POS_NOUN_PROPER, MOZC_POS_NOUN_PROPER, 100, "斉藤"),
            ],
        );

        let prefs = dict.lookup_prefix_candidates("おつ", 3);
        assert_eq!(prefs.len(), 3);
        assert_eq!(prefs[0], ("おつかれさま".to_string(), "お疲れ様".to_string()));
        assert_eq!(prefs[1], ("おつかれ".to_string(), "お疲れ".to_string()));

        // Reverse lookup picks lowest-cost reading and falls back for katakana
        assert_eq!(dict.reverse_lookup_reading("斉藤"), Some("さいとう".to_string()));
        assert_eq!(dict.reverse_lookup_reading("ラーメン"), Some("らーめん".to_string()));
        assert_eq!(dict.reverse_lookup_reading("存在しない漢字語"), None);

        // Bunsetsu segmentation attaches particles/auxiliaries & prefixes naturally
        let bunsetsu = dict.segment_reading_into_bunsetsu("きょうはおてんきです", &[]);
        assert_eq!(bunsetsu, vec!["きょうは", "おてんきです"]);
    }
}
