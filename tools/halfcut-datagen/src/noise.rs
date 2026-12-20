#![forbid(unsafe_code)]

//! Stochastic vowel-omission and physical QWERTY keyboard noise curriculum.

use crate::aligner::{AlignedClause, AlignedSegment};
use crate::prng::Xorshift64Star;
use crate::romaji::{RomajiOptions, RomajiScheme, kana_to_morae};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorruptionMode {
    FullRomaji,
    PartialVowelOmission,
    ConsonantSkeleton,
    QwertyNoise,
}

impl CorruptionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FullRomaji => "full_romaji",
            Self::PartialVowelOmission => "partial_vowel_omission",
            Self::ConsonantSkeleton => "consonant_skeleton",
            Self::QwertyNoise => "qwerty_noise",
        }
    }
}

/// Relative sampling weights for the 4 curriculum modes.
/// Defaults match `SPEC.md` §5: 20% / 35% / 30% / 15%.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurriculumWeights {
    pub full_romaji: u32,
    pub partial_vowel_omission: u32,
    pub consonant_skeleton: u32,
    pub qwerty_noise: u32,
    /// Probability (0..=100) of applying light typo noise to inline ASCII/code runs.
    pub ascii_typo_percent: u32,
}

impl Default for CurriculumWeights {
    fn default() -> Self {
        Self {
            full_romaji: 20,
            partial_vowel_omission: 35,
            consonant_skeleton: 30,
            qwerty_noise: 15,
            ascii_typo_percent: 10,
        }
    }
}

impl CurriculumWeights {
    pub fn total(&self) -> u32 {
        self.full_romaji
            .saturating_add(self.partial_vowel_omission)
            .saturating_add(self.consonant_skeleton)
            .saturating_add(self.qwerty_noise)
    }

    pub fn sample_mode(&self, rng: &mut Xorshift64Star) -> CorruptionMode {
        let total = self.total();
        if total == 0 {
            return CorruptionMode::FullRomaji;
        }
        let roll = (rng.next_u64() % (total as u64)) as u32;
        if roll < self.full_romaji {
            CorruptionMode::FullRomaji
        } else if roll < self.full_romaji + self.partial_vowel_omission {
            CorruptionMode::PartialVowelOmission
        } else if roll < self.full_romaji + self.partial_vowel_omission + self.consonant_skeleton {
            CorruptionMode::ConsonantSkeleton
        } else {
            CorruptionMode::QwertyNoise
        }
    }

    /// Parses a comma-separated 4-tuple `"full,partial,skeleton,qwerty"`.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let parts: Vec<&str> = spec.split(',').map(str::trim).collect();
        if parts.len() != 4 {
            return Err(format!(
                "expected 4 comma-separated weights (full,partial,skeleton,qwerty), got '{}'",
                spec
            ));
        }
        let parse_u32 = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| format!("invalid integer weight '{}'", s))
        };
        let w = Self {
            full_romaji: parse_u32(parts[0])?,
            partial_vowel_omission: parse_u32(parts[1])?,
            consonant_skeleton: parse_u32(parts[2])?,
            qwerty_noise: parse_u32(parts[3])?,
            ascii_typo_percent: Self::default().ascii_typo_percent,
        };
        if w.total() == 0 {
            return Err("sum of curriculum weights must be > 0".to_string());
        }
        Ok(w)
    }
}

#[inline]
fn is_ascii_vowel(b: u8) -> bool {
    matches!(b, b'a' | b'i' | b'u' | b'e' | b'o')
}

/// Adjacent keys on a standard ANSI QWERTY keyboard (lowercase ASCII).
pub fn qwerty_neighbors(c: char) -> &'static [char] {
    match c.to_ascii_lowercase() {
        'q' => &['w', 'a', '1', '2'],
        'w' => &['q', 'e', 'a', 's'],
        'e' => &['w', 'r', 's', 'd'],
        'r' => &['e', 't', 'd', 'f'],
        't' => &['r', 'y', 'f', 'g'],
        'y' => &['t', 'u', 'g', 'h'],
        'u' => &['y', 'i', 'h', 'j'],
        'i' => &['u', 'o', 'j', 'k'],
        'o' => &['i', 'p', 'k', 'l'],
        'p' => &['o', 'l'],
        'a' => &['q', 'w', 's', 'z'],
        's' => &['a', 'w', 'e', 'd', 'z', 'x'],
        'd' => &['s', 'e', 'r', 'f', 'x', 'c'],
        'f' => &['d', 'r', 't', 'g', 'c', 'v'],
        'g' => &['f', 't', 'y', 'h', 'v', 'b'],
        'h' => &['g', 'y', 'u', 'j', 'b', 'n'],
        'j' => &['h', 'u', 'i', 'k', 'n', 'm'],
        'k' => &['j', 'i', 'o', 'l', 'm'],
        'l' => &['k', 'o', 'p'],
        'z' => &['a', 's', 'x'],
        'x' => &['z', 's', 'd', 'c'],
        'c' => &['x', 'd', 'f', 'v'],
        'v' => &['c', 'f', 'g', 'b'],
        'b' => &['v', 'g', 'h', 'n'],
        'n' => &['b', 'h', 'j', 'm'],
        'm' => &['n', 'j', 'k'],
        '1' => &['2', 'q'],
        '2' => &['1', '3', 'q', 'w'],
        '3' => &['2', '4', 'w', 'e'],
        '4' => &['3', '5', 'e', 'r'],
        '5' => &['4', '6', 'r', 't'],
        '6' => &['5', '7', 't', 'y'],
        '7' => &['6', '8', 'y', 'u'],
        '8' => &['7', '9', 'u', 'i'],
        '9' => &['8', '0', 'i', 'o'],
        '0' => &['9', 'o', 'p'],
        _ => &[],
    }
}

/// Randomly samples natural Hepburn / Kunrei romaji options.
pub fn sample_romaji_options(rng: &mut Xorshift64Star) -> RomajiOptions {
    let scheme = if rng.chance_percent(70) {
        RomajiScheme::Hepburn
    } else {
        RomajiScheme::Kunrei
    };
    let double_n = rng.chance_percent(25);
    let sokuon_explicit = match rng.next_usize(10) {
        0 => Some("xtu"),
        1 => Some("ltu"),
        _ => None,
    };
    let wo_as_o = rng.chance_percent(15);
    let single_n_before_n = !double_n && rng.chance_percent(55);
    let trailing_ha_as_wa = rng.chance_percent(45);
    RomajiOptions {
        scheme,
        double_n,
        sokuon_explicit,
        wo_as_o,
        single_n_before_n,
        trailing_ha_as_wa,
    }
}

/// Applies Partial Vowel Omission: drops 30%–80% of non-initial vowels while
/// preserving word-initial vowels or standalone vowel morae when needed.
pub fn apply_partial_vowel_omission(morae: &[String], rng: &mut Xorshift64Star) -> String {
    let drop_prob = rng.gen_range_u32(30, 80);
    let mut out = String::new();

    for (m_idx, mora) in morae.iter().enumerate() {
        let bytes = mora.as_bytes();
        // Preserve standalone vowel morae (especially at word-initial position)
        let is_standalone_vowel = bytes.len() == 1 && is_ascii_vowel(bytes[0]);
        if is_standalone_vowel && (m_idx == 0 || rng.chance_percent(50)) {
            out.push(bytes[0] as char);
            continue;
        }

        for (c_idx, ch) in mora.chars().enumerate() {
            let is_initial = m_idx == 0 && c_idx == 0;
            if !is_initial
                && ch.is_ascii()
                && is_ascii_vowel(ch as u8)
                && rng.chance_percent(drop_prob)
            {
                continue;
            }
            out.push(ch);
        }
    }

    if out.is_empty() {
        for m in morae {
            out.push_str(m);
        }
    }
    out
}

/// Applies Pure Consonant Skeleton transform: drops internal vowels (optionally
/// keeping `a` at 30% probability or dropping all internal vowels), with optional
/// `n -> q` and sokuon `-> x` shortcuts at 20% probability.
pub fn apply_consonant_skeleton(morae: &[String], rng: &mut Xorshift64Star) -> String {
    let keep_a = rng.chance_percent(15);
    let keep_initial_vowel = rng.chance_percent(30);
    let n_to_q = rng.chance_percent(10);
    let sokuon_to_x = rng.chance_percent(10);
    let mut out = String::new();

    for (m_idx, mora) in morae.iter().enumerate() {
        let is_sokuon_chunk = mora == "xtu"
            || mora == "ltu"
            || (mora.len() == 1
                && m_idx + 1 < morae.len()
                && morae[m_idx + 1].starts_with(mora.as_str())
                && !is_ascii_vowel(mora.as_bytes()[0]));
        if is_sokuon_chunk && sokuon_to_x {
            out.push('x');
            continue;
        }

        if (mora == "n" || mora == "nn") && n_to_q {
            out.push('q');
            continue;
        }

        for (c_idx, ch) in mora.chars().enumerate() {
            let is_initial = m_idx == 0 && c_idx == 0;
            if ch.is_ascii() && is_ascii_vowel(ch as u8) {
                let keep = (is_initial && keep_initial_vowel) || (keep_a && ch == 'a');
                if !keep {
                    continue;
                }
            }
            out.push(ch);
        }
    }

    // Ensure non-empty output
    if out.is_empty() {
        if let Some(first) = morae.first().and_then(|m| m.chars().next()) {
            out.push(first);
        }
    }
    out
}

/// Applies a single physical QWERTY typo mutation to an ASCII string:
/// 0 = adjacent-key substitution, 1 = adjacent transposition,
/// 2 = accidental double-tap, 3 = 1-key omission.
pub fn apply_qwerty_noise(input: &str, rng: &mut Xorshift64Star) -> String {
    let mut chars: Vec<char> = input.chars().collect();
    if chars.is_empty() {
        return String::new();
    }

    let op = rng.next_usize(4);
    match op {
        // Adjacent-key substitution
        0 => {
            let candidates: Vec<usize> = chars
                .iter()
                .enumerate()
                .filter(|(_, c)| !qwerty_neighbors(**c).is_empty())
                .map(|(i, _)| i)
                .collect();
            if !candidates.is_empty() {
                let idx = candidates[rng.next_usize(candidates.len())];
                let neighbors = qwerty_neighbors(chars[idx]);
                let repl = neighbors[rng.next_usize(neighbors.len())];
                chars[idx] = if chars[idx].is_ascii_uppercase() {
                    repl.to_ascii_uppercase()
                } else {
                    repl
                }
            }
        }
        // Adjacent character transposition
        1 if chars.len() >= 2 => {
            let idx = rng.next_usize(chars.len() - 1);
            chars.swap(idx, idx + 1);
        }
        // Accidental double-tap
        2 => {
            let idx = rng.next_usize(chars.len());
            let ch = chars[idx];
            if ch.is_ascii_alphanumeric() {
                chars.insert(idx, ch);
            }
        }
        // 1-key omission (only if length >= 2 so we never wipe out a single-char input)
        3 if chars.len() >= 2 => {
            let idx = rng.next_usize(chars.len());
            chars.remove(idx);
        }
        _ => {
            // Fallback to substitution if transposition/omission unavailable
            let neighbors = qwerty_neighbors(chars[0]);
            if !neighbors.is_empty() {
                chars[0] = neighbors[rng.next_usize(neighbors.len())];
            }
        }
    }

    chars.into_iter().collect()
}

/// Renders an `AlignedClause` into a noisy ASCII keystroke input string using the
/// sampled `CorruptionMode`.
pub fn corrupt_clause(
    clause: &AlignedClause,
    mode: CorruptionMode,
    weights: &CurriculumWeights,
    rng: &mut Xorshift64Star,
) -> String {
    let romaji_opts = sample_romaji_options(rng);
    let mut input = String::new();

    for seg in &clause.segments {
        match seg {
            AlignedSegment::Ascii(text) => {
                // Keep ASCII/code identifiers verbatim most of the time, with occasional light typo noise.
                let sanitized: String = text
                    .chars()
                    .filter(|c| !matches!(*c as u32, 0x1C..=0x1F))
                    .collect();
                if !sanitized.is_empty()
                    && sanitized.len() >= 3
                    && sanitized.is_ascii()
                    && rng.chance_percent(weights.ascii_typo_percent)
                {
                    input.push_str(&apply_qwerty_noise(&sanitized, rng));
                } else {
                    input.push_str(&sanitized);
                }
            }
            AlignedSegment::KanaReading { kana, .. } => {
                let morae = kana_to_morae(kana, romaji_opts);
                let chunk = match mode {
                    CorruptionMode::FullRomaji => morae.join(""),
                    CorruptionMode::PartialVowelOmission => {
                        apply_partial_vowel_omission(&morae, rng)
                    }
                    CorruptionMode::ConsonantSkeleton => apply_consonant_skeleton(&morae, rng),
                    CorruptionMode::QwertyNoise => {
                        // Composable on top of full romaji (50%) or partial vowel omission (50%)
                        let base = if rng.chance_percent(50) {
                            morae.join("")
                        } else {
                            apply_partial_vowel_omission(&morae, rng)
                        };
                        apply_qwerty_noise(&base, rng)
                    }
                };
                input.push_str(&chunk);
            }
        }
    }

    // Never return an empty input for a valid clause; fall back to first char or raw romaji.
    if input.trim().is_empty() {
        for seg in &clause.segments {
            match seg {
                AlignedSegment::Ascii(t) => input.push_str(t),
                AlignedSegment::KanaReading { kana, .. } => {
                    input.push_str(&kana_to_morae(kana, romaji_opts).join(""));
                }
            }
        }
    }

    input
}
