#![forbid(unsafe_code)]

//! Halfcut training stream generator (`halfcut-datagen`).
//!
//! Zero-dependency Rust 2024 library and CLI for converting raw UTF-8 Japanese +
//! English/code corpora (or pre-annotated `surface\treading` TSV streams) into
//! packed `<IN>{input}<OUT>{target_utf8}<COMMIT>` byte streams ready for
//! `galois_03a_runner train-ime`.

pub mod aligner;
pub mod dict;
pub mod noise;
pub mod prng;
pub mod romaji;
pub mod splitter;
pub mod stream;

#[cfg(test)]
mod tests;

pub use aligner::{AlignConfig, AlignedClause, AlignedSegment, ReadingAligner};
pub use dict::ReadingTrie;
pub use noise::{CorruptionMode, CurriculumWeights, corrupt_clause};
pub use prng::Xorshift64Star;
pub use romaji::{
    RomajiOptions, RomajiScheme, is_kana, is_kanji, kana_to_morae, kana_to_romaji, to_hiragana,
};
pub use splitter::{
    SplitConfig, TOK_ALT, TOK_COMMIT, TOK_IN, TOK_OUT, sanitize_control_bytes, split_clauses,
};
pub use stream::{
    StreamRecord, StreamValidationError, format_inspect, parse_stream, validate_stream,
    write_record,
};

/// Summary statistics emitted by the generation pipeline.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenerationStats {
    pub total_clauses: usize,
    pub emitted_records: usize,
    pub skipped_unknown_kanji: usize,
    pub output_bytes: usize,
    pub dict_entries: usize,
    pub mode_full_romaji: usize,
    pub mode_partial_vowel_omission: usize,
    pub mode_consonant_skeleton: usize,
    pub mode_qwerty_noise: usize,
}

impl GenerationStats {
    pub fn coverage_percent(&self) -> f64 {
        if self.total_clauses == 0 {
            0.0
        } else {
            (self.emitted_records as f64) * 100.0 / (self.total_clauses as f64)
        }
    }

    /// Serializes stats as a clean JSON object with zero external dependencies.
    pub fn to_json(&self) -> String {
        format!(
            "{{\n  \"total_clauses\": {},\n  \"emitted_records\": {},\n  \"skipped_unknown_kanji\": {},\n  \"coverage_percent\": {:.2},\n  \"output_bytes\": {},\n  \"dict_entries\": {},\n  \"modes\": {{\n    \"full_romaji\": {},\n    \"partial_vowel_omission\": {},\n    \"consonant_skeleton\": {},\n    \"qwerty_noise\": {}\n  }}\n}}\n",
            self.total_clauses,
            self.emitted_records,
            self.skipped_unknown_kanji,
            self.coverage_percent(),
            self.output_bytes,
            self.dict_entries,
            self.mode_full_romaji,
            self.mode_partial_vowel_omission,
            self.mode_consonant_skeleton,
            self.mode_qwerty_noise,
        )
    }

    fn record_mode(&mut self, mode: CorruptionMode) {
        match mode {
            CorruptionMode::FullRomaji => self.mode_full_romaji += 1,
            CorruptionMode::PartialVowelOmission => self.mode_partial_vowel_omission += 1,
            CorruptionMode::ConsonantSkeleton => self.mode_consonant_skeleton += 1,
            CorruptionMode::QwertyNoise => self.mode_qwerty_noise += 1,
        }
    }
}

/// Processes raw UTF-8 Japanese + English/code text into packed `.hcstream` bytes.
pub fn process_raw_text(
    raw: &str,
    aligner: &ReadingAligner,
    split_cfg: SplitConfig,
    weights: &CurriculumWeights,
    rng: &mut Xorshift64Star,
    out: &mut Vec<u8>,
    stats: &mut GenerationStats,
) {
    stats.dict_entries = aligner.trie().len();
    let clauses = split_clauses(raw, split_cfg);

    for clause in clauses {
        stats.total_clauses += 1;
        match aligner.align_clause(&clause) {
            Some(aligned) => {
                let mode = weights.sample_mode(rng);
                let input = corrupt_clause(&aligned, mode, weights, rng);
                let before = out.len();
                write_record(out, &input, &aligned.surface);
                stats.output_bytes += out.len() - before;
                stats.emitted_records += 1;
                stats.record_mode(mode);
            }
            None => {
                stats.skipped_unknown_kanji += 1;
            }
        }
    }
}

/// Processes a pre-annotated `(surface\treading)` TSV stream into packed `.hcstream` bytes.
pub fn process_tsv_text(
    tsv: &str,
    aligner: &ReadingAligner,
    weights: &CurriculumWeights,
    rng: &mut Xorshift64Star,
    out: &mut Vec<u8>,
    stats: &mut GenerationStats,
) {
    stats.dict_entries = aligner.trie().len();

    for line in tsv.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let surface = parts.next().unwrap_or("").trim();
        let reading = parts.next().unwrap_or("").trim();
        if surface.is_empty() || reading.is_empty() {
            continue;
        }
        let clean_surface = sanitize_control_bytes(surface);
        let clean_reading = sanitize_control_bytes(reading);

        stats.total_clauses += 1;
        if let Some(aligned) = aligner.from_tsv_pair(&clean_surface, &clean_reading) {
            let mode = weights.sample_mode(rng);
            let input = corrupt_clause(&aligned, mode, weights, rng);
            let before = out.len();
            write_record(out, &input, &aligned.surface);
            stats.output_bytes += out.len() - before;
            stats.emitted_records += 1;
            stats.record_mode(mode);
        }
    }
}
