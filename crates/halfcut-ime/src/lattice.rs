//! Exact-reading Mozc OSS dictionary (`HCDICT01`) binary lexicon + Forward Viterbi &
//! Backward A* N-best Japanese Kana-Kanji lattice converter (`#![forbid(unsafe_code)]`, zero deps).

use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

pub const HCDICT_MAGIC: [u8; 8] = *b"HCDICT01";
pub const HCDICT_V2_MAGIC: [u8; 8] = *b"HCDICT02";
const SURFACE_SAME_AS_READING: u16 = 0xFFFF;
const MAX_WORD_CHARS: usize = 24;
const MAX_SPAN_ENTRIES: usize = 24;
const MAX_FULL_SPAN_ENTRIES: usize = 36;
const UNKNOWN_CHAR_COST: i32 = 11_000;
const ASCII_RUN_COST: i32 = 2_200;
const MOZC_POS_NOUN_SAHEN: u16 = 1841;
const MOZC_POS_NOUN_GENERAL: u16 = 1851;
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
/// `%LOCALAPPDATA%\Halfcut\models`, and `%ProgramFiles%\Halfcut\models`.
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
                .join("Halfcut")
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

    /// Runs exact-reading Forward Viterbi + Backward A* search over `yomi`, returning up to
    /// `max_candidates` distinct full-span surface strings in non-decreasing Mozc lattice cost order.
    pub fn convert_nbest(&self, yomi: &str, max_candidates: usize) -> Vec<LatticePath> {
        if yomi.is_empty() || max_candidates == 0 {
            return Vec::new();
        }

        let mut char_byte_offsets: Vec<usize> = yomi.char_indices().map(|(i, _)| i).collect();
        let chars: Vec<char> = yomi.chars().collect();
        let n_chars = chars.len();
        char_byte_offsets.push(yomi.len());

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
            min_prefix_cost: i64,
        }

        let mut arena_surfaces = String::new();
        let mut nodes: Vec<Node> = Vec::with_capacity(n_chars * 12 + 2);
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
            min_prefix_cost: 0,
        });

        let mut ending_at: Vec<Vec<usize>> = vec![Vec::new(); n_chars + 1];
        let mut starting_at: Vec<Vec<usize>> = vec![Vec::new(); n_chars + 1];
        ending_at[0].push(0);

        for i in 0..n_chars {
            let b_start = char_byte_offsets[i];
            let max_j = (i + MAX_WORD_CHARS).min(n_chars);
            let mut covered_single_char = false;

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

                if j == i + 1 && e_end > e_start {
                    covered_single_char = true;
                }

                for (e_idx, entry) in self.entries[e_start..e_end].iter().enumerate() {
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
                        min_prefix_cost: i64::MAX / 4,
                    });
                    starting_at[i].push(node_id);
                    ending_at[j].push(node_id);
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
                let node_id = nodes.len();
                nodes.push(Node {
                    start_char: i,
                    end_char: i + 1,
                    lid: 0,
                    rid: 0,
                    word_cost: UNKNOWN_CHAR_COST,
                    surface_start: s_start,
                    surface_end: s_end,
                    from_dict_entry: None,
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
        let mut expansions = 0usize;

        while let Some(Reverse(state)) = heap.pop() {
            expansions += 1;
            if expansions > MAX_ASTAR_EXPANSIONS {
                break;
            }

            let cur = &nodes[state.node_id];
            if cur.start_char == 0 {
                // Reached first word right after BOS (`prev_id == 0`)!
                let mut full_surface = String::with_capacity(yomi.len());
                let mut segments = Vec::with_capacity(state.tail_nodes.len());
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

            let is_sokuon_bridge =
                cur.from_dict_entry.is_none() && cur.word_cost == DOUBLE_SOKUON_BRIDGE_COST;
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

        results
    }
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
}
