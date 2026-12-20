#![forbid(unsafe_code)]

//! Halfcut DFA: zero-dependency RFC-3629 UTF-8 validator, causal subword cutter,
//! and IME clause stream framing.

/// Control byte marking the start of raw IME input (e.g., romaji or kana).
pub const TOK_IN: u8 = 0x1C;
/// Control byte separating raw IME input from converted UTF-8 output.
pub const TOK_OUT: u8 = 0x1D;
/// Control byte committing the converted UTF-8 output clause.
pub const TOK_COMMIT: u8 = 0x1E;
/// Control byte marking an alternative candidate boundary.
pub const TOK_ALT: u8 = 0x1F;

/// Maximum number of UTF-8 bytes in a single Unicode scalar value.
pub const MAX_B_PER_CHAR: usize = 4;
/// Maximum number of Unicode scalar values per subword.
pub const MAX_C_PER_WORD: usize = 4;
/// Exclusive upper bound on bytes per subword (valid subwords are `1..=9` bytes).
pub const MAX_B_PER_WORD: usize = 10;

/// Maximum inclusive byte length of a single subword emitted by [`SubwordCutter`].
const MAX_SUBWORD_BYTES: usize = MAX_B_PER_WORD - 1;

/// Invalid-transition sentinel stored in the DFA transition table.
const INVALID: u8 = 0xFF;

/// Number of states in the RFC-3629 UTF-8 DFA.
const NUM_STATES: usize = 8;

/// 8-state RFC-3629 UTF-8 validation DFA compatible with Galois-02/03a.
///
/// States:
/// - `0`: codepoint boundary
/// - `1`: expecting 1 continuation byte (`0x80..=0xBF` -> `0`)
/// - `2`: expecting 2 continuation bytes (`0x80..=0xBF` -> `1`)
/// - `3`: expecting 3 continuation bytes (`0x80..=0xBF` -> `2`)
/// - `4`: after `0xE0` (allows `0xA0..=0xBF` -> `1`)
/// - `5`: after `0xED` (allows `0x80..=0x9F` -> `1`, rejecting UTF-16 surrogates)
/// - `6`: after `0xF0` (allows `0x90..=0xBF` -> `2`)
/// - `7`: after `0xF4` (allows `0x80..=0x8F` -> `2`)
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Utf8Dfa {
    /// Transition table indexed by `[state][byte]`. `INVALID` (0xFF) marks illegal transitions.
    table: [[u8; 256]; NUM_STATES],
}

/// Global compile-time instance of the RFC-3629 UTF-8 DFA.
pub static UTF8_DFA: Utf8Dfa = Utf8Dfa::new();

impl Utf8Dfa {
    /// Builds the 8-state RFC-3629 transition table at compile time.
    pub const fn new() -> Self {
        let mut table = [[INVALID; 256]; NUM_STATES];

        // State 0: lead bytes.
        let mut b: usize = 0;
        while b <= 0x7F {
            table[0][b] = 0;
            b += 1;
        }
        // Overlong 0xC0..=0xC1 remain INVALID.
        let mut b: usize = 0xC2;
        while b <= 0xDF {
            table[0][b] = 1;
            b += 1;
        }
        table[0][0xE0] = 4;
        let mut b: usize = 0xE1;
        while b <= 0xEC {
            table[0][b] = 2;
            b += 1;
        }
        table[0][0xED] = 5;
        let mut b: usize = 0xEE;
        while b <= 0xEF {
            table[0][b] = 2;
            b += 1;
        }
        table[0][0xF0] = 6;
        let mut b: usize = 0xF1;
        while b <= 0xF3 {
            table[0][b] = 3;
            b += 1;
        }
        table[0][0xF4] = 7;
        // 0xF5..=0xFF remain INVALID.

        // States 1..=3: generic continuation bytes 0x80..=0xBF -> state - 1.
        let mut b: usize = 0x80;
        while b <= 0xBF {
            table[1][b] = 0;
            table[2][b] = 1;
            table[3][b] = 2;
            b += 1;
        }

        // State 4: after 0xE0 -> allows 0xA0..=0xBF -> 1 (rejects overlong 3-byte sequences).
        let mut b: usize = 0xA0;
        while b <= 0xBF {
            table[4][b] = 1;
            b += 1;
        }

        // State 5: after 0xED -> allows 0x80..=0x9F -> 1 (rejects UTF-16 surrogates U+D800..=U+DFFF).
        let mut b: usize = 0x80;
        while b <= 0x9F {
            table[5][b] = 1;
            b += 1;
        }

        // State 6: after 0xF0 -> allows 0x90..=0xBF -> 2 (rejects overlong 4-byte sequences).
        let mut b: usize = 0x90;
        while b <= 0xBF {
            table[6][b] = 2;
            b += 1;
        }

        // State 7: after 0xF4 -> allows 0x80..=0x8F -> 2 (rejects codepoints > U+10FFFF).
        let mut b: usize = 0x80;
        while b <= 0x8F {
            table[7][b] = 2;
            b += 1;
        }

        Self { table }
    }

    /// Returns `true` if `byte` is a valid RFC-3629 transition from `state & 7`.
    pub fn is_valid(&self, state: u8, byte: u8) -> bool {
        self.table[(state & 7) as usize][byte as usize] != INVALID
    }

    /// Performs a strict transition from `state & 7` on `byte`.
    ///
    /// Returns `None` if the transition is invalid according to RFC-3629.
    pub fn step_strict(&self, state: u8, byte: u8) -> Option<u8> {
        let next = self.table[(state & 7) as usize][byte as usize];
        if next == INVALID { None } else { Some(next) }
    }

    /// Resynchronizing step matching Galois-02:
    /// if the transition from `state & 7` is valid, returns it;
    /// otherwise, if the transition from state `0` is valid, returns that;
    /// otherwise returns `0`.
    pub fn step(&self, state: u8, byte: u8) -> u8 {
        if let Some(next) = self.step_strict(state & 7, byte) {
            next
        } else {
            self.step_strict(0, byte).unwrap_or_default()
        }
    }

    /// Returns a 256-entry mask of bytes permitted to be emitted from `state & 7`.
    pub fn allowed_output_mask(&self, state: u8, allow_commit: bool) -> [bool; 256] {
        let s = (state & 7) as usize;
        let mut mask = [false; 256];
        if s == 0 {
            mask[0x09] = true; // '\t'
            mask[0x0A] = true; // '\n'
            if allow_commit {
                mask[TOK_COMMIT as usize] = true;
            }
            for item in mask.iter_mut().take(0x7E_usize + 1).skip(0x20) {
                *item = true;
            }
            for (b, item) in mask.iter_mut().enumerate().take(0xF4_usize + 1).skip(0xC2) {
                *item = self.table[0][b] != INVALID;
            }
        } else {
            for (b, item) in mask.iter_mut().enumerate() {
                *item = self.table[s][b] != INVALID;
            }
        }
        mask
    }
}

impl Default for Utf8Dfa {
    fn default() -> Self {
        Self::new()
    }
}

/// Coarse character classification used by [`SubwordCutter`] for causal boundaries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CharClass {
    Whitespace,
    AsciiIdent,
    AsciiPunct,
    ClauseAnchor,
    CjkKana,
    CjkOther,
}

/// FNV-1a byte hash with final avalanche mixing.
pub fn fnv1a_bytes(seed: u32, bytes: &[u8]) -> u32 {
    let mut h = seed;
    for &b in bytes {
        h ^= b as u32;
        h = h.wrapping_mul(16_777_619);
    }
    h ^= h >> 13;
    h.wrapping_mul(0x5bd1_e995)
}

/// Classifies a single UTF-8 encoded codepoint slice into a [`CharClass`].
pub fn classify_utf8_char(ch: &[u8]) -> CharClass {
    if ch.is_empty() {
        return CharClass::AsciiPunct;
    }
    if ch.len() == 1 {
        let b = ch[0];
        return match b {
            TOK_IN..=TOK_ALT | b'\n' | b'.' | b';' | b'{' | b'}' => CharClass::ClauseAnchor,
            b' ' | b'\t' | b'\r' | 0x0B | 0x0C => CharClass::Whitespace,
            b'0'..=b'9' | b'A'..=b'Z' | b'a'..=b'z' | b'_' => CharClass::AsciiIdent,
            _ => CharClass::AsciiPunct,
        };
    }

    let Some(s) = core::str::from_utf8(ch).ok() else {
        return CharClass::CjkOther;
    };
    let Some(c) = s.chars().next() else {
        return CharClass::AsciiPunct;
    };

    match c {
        '。' | '、' | '！' | '？' => CharClass::ClauseAnchor,
        '\u{3040}'..='\u{309F}' | '\u{30A0}'..='\u{30FF}' => CharClass::CjkKana,
        _ if c.is_whitespace() => CharClass::Whitespace,
        _ => CharClass::CjkOther,
    }
}

/// Self-synchronizing causal zero-lookahead subword cutter.
#[derive(Clone, Debug)]
pub struct SubwordCutter {
    dfa_state: u8,
    bytes_in_word: usize,
    chars_in_word: usize,
    char_buf: [u8; MAX_B_PER_CHAR],
    char_len: usize,
    prev_class: Option<CharClass>,
    prev_char_hash: u32,
}

impl SubwordCutter {
    pub fn new() -> Self {
        Self {
            dfa_state: 0,
            bytes_in_word: 0,
            chars_in_word: 0,
            char_buf: [0; MAX_B_PER_CHAR],
            char_len: 0,
            prev_class: None,
            prev_char_hash: 0x811C_9DC5,
        }
    }

    pub fn reset(&mut self) {
        self.dfa_state = 0;
        self.bytes_in_word = 0;
        self.chars_in_word = 0;
        self.char_buf = [0; MAX_B_PER_CHAR];
        self.char_len = 0;
        self.prev_class = None;
        self.prev_char_hash = 0x811C_9DC5;
    }

    pub fn push_byte(&mut self, byte: u8) -> Option<usize> {
        let prev_state = self.dfa_state;
        self.bytes_in_word += 1;

        match UTF8_DFA.step_strict(prev_state, byte) {
            Some(next_state) => {
                if self.char_len < MAX_B_PER_CHAR {
                    self.char_buf[self.char_len] = byte;
                    self.char_len += 1;
                }
                self.dfa_state = next_state;

                if next_state == 0 {
                    let ch = &self.char_buf[..self.char_len];
                    let class = classify_utf8_char(ch);
                    let char_hash = fnv1a_bytes(0x811C_9DC5, ch);
                    let rolling_hash = fnv1a_bytes(self.prev_char_hash, ch);

                    self.chars_in_word += 1;
                    self.char_len = 0;

                    let class_transition = match self.prev_class {
                        Some(prev) => prev != class,
                        None => false,
                    };

                    let should_cut = class == CharClass::ClauseAnchor
                        || class_transition
                        || self.chars_in_word >= MAX_C_PER_WORD
                        || self.bytes_in_word + MAX_B_PER_CHAR >= MAX_B_PER_WORD
                        || (self.chars_in_word >= 2 && (rolling_hash & 3) == 0);

                    self.prev_class = Some(class);
                    self.prev_char_hash = char_hash;

                    if should_cut {
                        return Some(self.finish_word());
                    }
                } else if self.bytes_in_word >= MAX_SUBWORD_BYTES {
                    return Some(self.finish_word());
                }
            }
            None => {
                self.char_len = 0;
                self.dfa_state = 0;
                self.chars_in_word += 1;
                self.prev_class = Some(CharClass::AsciiPunct);
                self.prev_char_hash = fnv1a_bytes(0x811C_9DC5, &[byte]);

                if self.bytes_in_word >= MAX_SUBWORD_BYTES
                    || (TOK_IN..=TOK_ALT).contains(&byte)
                    || self.chars_in_word >= MAX_C_PER_WORD
                    || self.bytes_in_word + MAX_B_PER_CHAR >= MAX_B_PER_WORD
                {
                    return Some(self.finish_word());
                }
            }
        }

        None
    }

    pub fn flush_tail(&mut self) -> Option<usize> {
        if self.bytes_in_word == 0 {
            None
        } else {
            Some(self.finish_word())
        }
    }

    pub fn segment_bytes(seq: &[u8]) -> Vec<(usize, usize)> {
        let mut cutter = Self::new();
        let mut spans = Vec::new();
        let mut start = 0;

        for (idx, &byte) in seq.iter().enumerate() {
            if let Some(len) = cutter.push_byte(byte) {
                debug_assert_eq!(idx + 1 - start, len);
                debug_assert!((1..=MAX_SUBWORD_BYTES).contains(&len));
                spans.push((start, len));
                start += len;
            }
        }

        if let Some(len) = cutter.flush_tail() {
            debug_assert_eq!(seq.len() - start, len);
            debug_assert!((1..=MAX_SUBWORD_BYTES).contains(&len));
            spans.push((start, len));
            start += len;
        }

        debug_assert_eq!(start, seq.len());
        spans
    }

    fn finish_word(&mut self) -> usize {
        let len = self.bytes_in_word;
        self.bytes_in_word = 0;
        self.chars_in_word = 0;
        self.char_len = 0;
        len
    }
}

impl Default for SubwordCutter {
    fn default() -> Self {
        Self::new()
    }
}

pub fn encode_ime_clause(raw_input: &[u8], converted_utf8: &[u8], out: &mut Vec<u8>) {
    out.push(TOK_IN);
    for &b in raw_input {
        if !(TOK_IN..=TOK_ALT).contains(&b) {
            out.push(b);
        }
    }
    out.push(TOK_OUT);
    out.extend_from_slice(converted_utf8);
    out.push(TOK_COMMIT);
}

pub fn target_loss_mask(stream: &[u8]) -> Vec<f32> {
    let mut mask = Vec::with_capacity(stream.len());
    let mut in_output = false;

    for &b in stream {
        if b == TOK_OUT {
            in_output = true;
            mask.push(0.0);
        } else if b == TOK_COMMIT {
            mask.push(if in_output { 1.0 } else { 0.0 });
            in_output = false;
        } else if b == TOK_IN || b == TOK_ALT {
            in_output = false;
            mask.push(0.0);
        } else {
            mask.push(if in_output { 1.0 } else { 0.0 });
        }
    }

    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhaustive_state_byte_transitions() {
        for state in 0u8..8 {
            for byte in 0u8..=255 {
                let valid = UTF8_DFA.is_valid(state, byte);
                let strict = UTF8_DFA.step_strict(state, byte);
                assert_eq!(valid, strict.is_some());
                if let Some(next) = strict {
                    assert!(next < 8);
                    assert_eq!(UTF8_DFA.step(state, byte), next);
                } else {
                    let expected = UTF8_DFA.step_strict(0, byte).unwrap_or(0);
                    assert_eq!(UTF8_DFA.step(state, byte), expected);
                }
            }
        }
    }

    #[test]
    fn dfa_accepts_only_valid_rfc3629_sequences() {
        for b0 in 0u8..=255 {
            let seq = [b0];
            let accepted = UTF8_DFA.step_strict(0, b0) == Some(0);
            assert_eq!(accepted, core::str::from_utf8(&seq).is_ok());
        }
        for b0 in 0xC0u8..=0xFF {
            let Some(s1) = UTF8_DFA.step_strict(0, b0) else {
                for b1 in 0u8..=255 {
                    assert!(core::str::from_utf8(&[b0, b1]).is_err());
                }
                continue;
            };
            if s1 == 0 {
                continue;
            }
            for b1 in 0u8..=255 {
                let seq = [b0, b1];
                let accepted = UTF8_DFA.step_strict(s1, b1) == Some(0);
                assert_eq!(accepted, core::str::from_utf8(&seq).is_ok());
            }
        }
        for b0 in [0xE0u8, 0xE1, 0xE3, 0xEC, 0xED, 0xEE, 0xEF] {
            for b1 in 0u8..=255 {
                let s1 = UTF8_DFA.step_strict(0, b0).unwrap();
                match UTF8_DFA.step_strict(s1, b1) {
                    None => {
                        for b2 in [0x80u8, 0x9F, 0xA0, 0xBF] {
                            assert!(core::str::from_utf8(&[b0, b1, b2]).is_err());
                        }
                    }
                    Some(s2) => {
                        for b2 in 0u8..=255 {
                            let seq = [b0, b1, b2];
                            let accepted = UTF8_DFA.step_strict(s2, b2) == Some(0);
                            assert_eq!(accepted, core::str::from_utf8(&seq).is_ok());
                        }
                    }
                }
            }
        }
        let cases: &[(&[u8], bool)] = &[
            (&[0xF0, 0x8F, 0xBF, 0xBF], false),
            (&[0xF0, 0x90, 0x80, 0x80], true),
            (&[0xF4, 0x8F, 0xBF, 0xBF], true),
            (&[0xF4, 0x90, 0x80, 0x80], false),
            (&[0xF5, 0x80, 0x80, 0x80], false),
            (&[0xED, 0xA0, 0x80], false),
            (&[0xED, 0xBF, 0xBF], false),
            (&[0xE0, 0x9F, 0xBF], false),
            (&[0xC0, 0xAF], false),
            (&[0xC1, 0xBF], false),
        ];
        for &(seq, expected) in cases {
            let mut state = 0u8;
            let mut ok = true;
            for &b in seq {
                match UTF8_DFA.step_strict(state, b) {
                    Some(next) => state = next,
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            let accepted = ok && state == 0;
            assert_eq!(accepted, expected, "seq={seq:02X?}");
            assert_eq!(
                accepted,
                core::str::from_utf8(seq).is_ok(),
                "seq={seq:02X?}"
            );
        }
    }

    #[test]
    fn allowed_output_mask_blocks_invalid_and_controls() {
        let mask_no_commit = UTF8_DFA.allowed_output_mask(0, false);
        assert!(mask_no_commit[0x09]);
        assert!(mask_no_commit[0x0A]);
        assert!(!mask_no_commit[TOK_IN as usize]);
        assert!(!mask_no_commit[TOK_OUT as usize]);
        assert!(!mask_no_commit[TOK_COMMIT as usize]);
        assert!(!mask_no_commit[TOK_ALT as usize]);
        assert!(!mask_no_commit[0x00]);
        assert!(!mask_no_commit[0x0D]);
        assert!(!mask_no_commit[0x7F]);
        assert!(!mask_no_commit[0xC0]);
        assert!(!mask_no_commit[0xC1]);
        assert!(!mask_no_commit[0xF5]);
        assert!(!mask_no_commit[0xFF]);
        let mask_commit = UTF8_DFA.allowed_output_mask(0, true);
        assert!(mask_commit[TOK_COMMIT as usize]);
    }

    #[test]
    fn subword_cutter_streaming_matches_segment_bytes_and_bounds() {
        let mut mixed = Vec::new();
        encode_ime_clause(
            b"watashiha rust de IME wo tukuru.",
            "私はRustでIMEを作る。fn main() { let x = 1; }\n".as_bytes(),
            &mut mixed,
        );
        mixed.extend_from_slice("🚀🎉日本語テスト".as_bytes());
        mixed.extend_from_slice(&[0xFF, 0xFE, 0x80, 0x81, 0xE0, 0x80, 0xAF, 0xED, 0xA0, 0x80]);

        let spans = SubwordCutter::segment_bytes(&mixed);
        assert!(!spans.is_empty());

        let mut covered = 0usize;
        for &(start, len) in &spans {
            assert_eq!(start, covered);
            assert!((1..=9).contains(&len), "span len={len} out of 1..=9");
            covered += len;
        }
        assert_eq!(covered, mixed.len());

        let mut cutter = SubwordCutter::new();
        let mut streamed_spans = Vec::new();
        let mut cur_start = 0usize;
        for (i, &b) in mixed.iter().enumerate() {
            if let Some(len) = cutter.push_byte(b) {
                streamed_spans.push((cur_start, len));
                cur_start += len;
                assert_eq!(cur_start, i + 1);
            }
        }
        if let Some(len) = cutter.flush_tail() {
            streamed_spans.push((cur_start, len));
            cur_start += len;
        }
        assert_eq!(cur_start, mixed.len());
        assert_eq!(spans, streamed_spans);
    }

    #[test]
    fn classify_utf8_char_handles_expected_classes() {
        assert_eq!(classify_utf8_char(b" "), CharClass::Whitespace);
        assert_eq!(classify_utf8_char(b"\t"), CharClass::Whitespace);
        assert_eq!(classify_utf8_char(b"\n"), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char(b"."), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char(&[TOK_IN]), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char(&[TOK_OUT]), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char(&[TOK_COMMIT]), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char(&[TOK_ALT]), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char(b"a"), CharClass::AsciiIdent);
        assert_eq!(classify_utf8_char("。".as_bytes()), CharClass::ClauseAnchor);
        assert_eq!(classify_utf8_char("あ".as_bytes()), CharClass::CjkKana);
        assert_eq!(classify_utf8_char("ア".as_bytes()), CharClass::CjkKana);
        assert_eq!(classify_utf8_char("漢".as_bytes()), CharClass::CjkOther);
    }

    #[test]
    fn encode_ime_clause_and_target_loss_mask() {
        let mut stream = Vec::new();
        encode_ime_clause(
            &[b'k', TOK_OUT, b'a', TOK_COMMIT, b'n', TOK_ALT, b'a'],
            "かな".as_bytes(),
            &mut stream,
        );
        encode_ime_clause(b"test", "テスト".as_bytes(), &mut stream);
        let mask = target_loss_mask(&stream);
        assert_eq!(mask.len(), stream.len());
        assert_eq!(mask[0], 0.0);
        assert_eq!(*mask.last().unwrap(), 1.0);
    }
}
