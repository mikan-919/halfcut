//! Deterministic Kunrei/Hepburn romaji-to-hiragana, hiragana-to-katakana,
//! canonical romaji projection, and consonant-shorthand classification with zero dependencies.

/// Punctuation conversion style for `,` and `.` in Japanese input mode.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PunctuationStyle {
    /// `、` and `。` (standard Japanese).
    #[default]
    ToutenKuten,
    /// `，` and `．` (academic / technical full-width comma and period).
    CommaPeriod,
    /// `、` and `．`.
    ToutenPeriod,
    /// `，` and `。`.
    CommaKuten,
}

impl PunctuationStyle {
    #[inline]
    pub const fn comma(self) -> char {
        match self {
            Self::ToutenKuten | Self::ToutenPeriod => '、',
            Self::CommaPeriod | Self::CommaKuten => '，',
        }
    }

    #[inline]
    pub const fn period(self) -> char {
        match self {
            Self::ToutenKuten | Self::CommaKuten => '。',
            Self::CommaPeriod | Self::ToutenPeriod => '．',
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ToutenKuten => "touten_kuten",
            Self::CommaPeriod => "comma_period",
            Self::ToutenPeriod => "touten_period",
            Self::CommaKuten => "comma_kuten",
        }
    }

    pub fn from_str_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "touten_kuten" | "toutenkuten" | "、。" => Some(Self::ToutenKuten),
            "comma_period" | "commaperiod" | "，．" => Some(Self::CommaPeriod),
            "touten_period" | "toutenperiod" | "、．" => Some(Self::ToutenPeriod),
            "comma_kuten" | "commakuten" | "，。" => Some(Self::CommaKuten),
            _ => None,
        }
    }
}

/// Custom romaji-to-kana mapping table (e.g. AZIK or user-defined chords).
/// Rules are normalized to lowercase keys and sorted longest-first for greedy matching.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomRomajiTable {
    rules: Vec<(String, String)>,
}

impl CustomRomajiTable {
    pub fn new() -> Self {
        Self { rules: Vec::new() }
    }

    pub fn from_rules(rules: Vec<(String, String)>) -> Self {
        let mut normalized: Vec<(String, String)> = Vec::with_capacity(rules.len());
        for (raw_k, v) in rules {
            let k = raw_k.trim().to_ascii_lowercase();
            if k.is_empty() || v.is_empty() {
                continue;
            }
            if let Some(existing) = normalized.iter_mut().find(|(ek, _)| ek == &k) {
                existing.1 = v;
            } else {
                normalized.push((k, v));
            }
        }
        normalized.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
        Self { rules: normalized }
    }

    pub fn from_tsv(content: &str) -> Self {
        Self {
            rules: parse_romaji_tsv(content),
        }
    }

    pub fn rules(&self) -> &[(String, String)] {
        &self.rules
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn load_from_file(path: &std::path::Path) -> Result<Self, String> {
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Ok(Self::from_tsv(&content))
    }
}

/// Parses a TSV custom romaji table (`key<TAB>output`), ignoring blank lines,
/// `#` comments, and an optional leading UTF-8 BOM.
/// Keys are lowercased, deduplicated (last entry wins), and sorted longest-first.
pub fn parse_romaji_tsv(content: &str) -> Vec<(String, String)> {
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut rules: Vec<(String, String)> = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = line.split_once('\t') else {
            continue;
        };
        let key = raw_key.trim().to_ascii_lowercase();
        let val = raw_val.trim_matches(|c| c == '\r' || c == '\n');
        if key.is_empty() || val.is_empty() {
            continue;
        }
        if let Some(existing) = rules.iter_mut().find(|(k, _)| k == &key) {
            existing.1 = val.to_string();
        } else {
            rules.push((key, val.to_string()));
        }
    }
    rules.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    rules
}

/// Converts a single ASCII symbol character to its standard Japanese full-width symbol counterpart.
#[inline]
pub const fn ascii_to_fullwidth_symbol(ch: char) -> Option<char> {
    match ch {
        '(' => Some('（'),
        ')' => Some('）'),
        ':' => Some('：'),
        ';' => Some('；'),
        '<' => Some('＜'),
        '>' => Some('＞'),
        '{' => Some('｛'),
        '}' => Some('｝'),
        '=' => Some('＝'),
        '+' => Some('＋'),
        '*' => Some('＊'),
        '@' => Some('＠'),
        '#' => Some('＃'),
        '$' => Some('＄'),
        '%' => Some('％'),
        '&' => Some('＆'),
        '\'' => Some('’'),
        '"' => Some('”'),
        '-' => Some('－'),
        '.' => Some('．'),
        ',' => Some('，'),
        '[' => Some('［'),
        ']' => Some('］'),
        '?' => Some('？'),
        '!' => Some('！'),
        '/' => Some('／'),
        '~' => Some('～'),
        _ => None,
    }
}

/// Expands ASCII symbol characters in `raw` into useful full-width/Japanese symbol candidate variants.
/// Returns an empty `Vec` if `raw` contains no mappable ASCII symbols.
pub fn fullwidth_symbol_variants(raw: &str) -> Vec<String> {
    if !raw.chars().any(|c| ascii_to_fullwidth_symbol(c).is_some()) {
        return Vec::new();
    }
    let mut out = Vec::new();

    // Variant 1: pure full-width symbol conversion
    let fw: String = raw
        .chars()
        .map(|c| ascii_to_fullwidth_symbol(c).unwrap_or(c))
        .collect();
    if fw != raw {
        out.push(fw);
    }

    // Variant 2: Japanese typographic punctuation/brackets variant
    let jp: String = raw
        .chars()
        .map(|c| match c {
            '-' => 'ー',
            '.' => '。',
            ',' => '、',
            '[' => '「',
            ']' => '」',
            '/' => '・',
            '~' => '〜',
            other => ascii_to_fullwidth_symbol(other).unwrap_or(other),
        })
        .collect();
    if jp != raw && !out.contains(&jp) {
        out.push(jp);
    }

    // Variant 3: straight full-width apostrophe/quotation marks when quotes are present
    if raw.contains('\'') || raw.contains('"') {
        let straight: String = raw
            .chars()
            .map(|c| match c {
                '\'' => '＇',
                '"' => '＂',
                other => ascii_to_fullwidth_symbol(other).unwrap_or(other),
            })
            .collect();
        if straight != raw && !out.contains(&straight) {
            out.push(straight);
        }
    }

    out
}

/// Converts Romaji to Hiragana with explicit trailing-`n`, punctuation style, and custom rule overrides.
/// Custom rules are matched longest-first and take priority over the built-in table (supporting AZIK, etc.).
/// Also expands extended full-width symbols (`( ) : ; < > { } = + * @ # $ % & ' "`).
pub fn romaji_to_hiragana_with_options(
    raw: &str,
    resolve_trailing_n: bool,
    punct: PunctuationStyle,
    custom_rules: &[(String, String)],
) -> String {
    convert_romaji_core(raw, resolve_trailing_n, punct, custom_rules, true)
}

/// Maps a JIS 106/109 physical ASCII key (plus `shift` state) to its standard kana character.
/// Returns `Some('゛')` for `@` (dakuten), `Some('゜')` for `[` (handakuten),
/// and combines standard small kana on Shift (`E`→`ぃ`, `Z`→`っ`, Shift+`3`..`9`→`ぁ`..`ょ`, Shift+`0`→`を`).
pub fn jis_kana_from_ascii_key(ch: char, shift: bool) -> Option<char> {
    if shift {
        match ch.to_ascii_lowercase() {
            '3' | '#' => return Some('ぁ'),
            '4' | '$' => return Some('ぅ'),
            '5' | '%' => return Some('ぇ'),
            '6' | '&' => return Some('ぉ'),
            '7' | '\'' => return Some('ゃ'),
            '8' | '(' => return Some('ゅ'),
            '9' | ')' => return Some('ょ'),
            '0' => return Some('を'),
            'e' => return Some('ぃ'),
            'z' => return Some('っ'),
            '[' | '{' => return Some('「'),
            ']' | '}' => return Some('」'),
            ',' | '<' => return Some('、'),
            '.' | '>' => return Some('。'),
            '/' | '?' => return Some('・'),
            '_' | '\\' => return Some('ろ'),
            '|' | '\u{00A5}' => return Some('ー'),
            _ => {}
        }
    }

    match ch {
        // Already-shifted ASCII symbols (in case caller passes the shifted character with `shift = false`)
        '#' => Some('ぁ'),
        '$' => Some('ぅ'),
        '%' => Some('ぇ'),
        '&' => Some('ぉ'),
        '\'' => Some('ゃ'),
        '(' => Some('ゅ'),
        ')' => Some('ょ'),
        '{' => Some('「'),
        '}' => Some('」'),
        '<' => Some('、'),
        '>' => Some('。'),
        '?' => Some('・'),
        'E' => Some('ぃ'),
        'Z' => Some('っ'),
        // Number row
        '1' => Some('ぬ'),
        '2' => Some('ふ'),
        '3' => Some('あ'),
        '4' => Some('う'),
        '5' => Some('え'),
        '6' => Some('お'),
        '7' => Some('や'),
        '8' => Some('ゆ'),
        '9' => Some('よ'),
        '0' => Some('わ'),
        '-' => Some('ほ'),
        '^' => Some('へ'),
        '|' | '\u{00A5}' => Some('ー'),
        // Top row (Q..P, @, [)
        'q' | 'Q' => Some('た'),
        'w' | 'W' => Some('て'),
        'e' => Some('い'),
        'r' | 'R' => Some('す'),
        't' | 'T' => Some('か'),
        'y' | 'Y' => Some('ん'),
        'u' | 'U' => Some('な'),
        'i' | 'I' => Some('に'),
        'o' | 'O' => Some('ら'),
        'p' | 'P' => Some('せ'),
        '@' => Some('゛'),
        '[' => Some('゜'),
        // Home row (A..;, :, ])
        'a' | 'A' => Some('ち'),
        's' | 'S' => Some('と'),
        'd' | 'D' => Some('し'),
        'f' | 'F' => Some('は'),
        'g' | 'G' => Some('き'),
        'h' | 'H' => Some('く'),
        'j' | 'J' => Some('ま'),
        'k' | 'K' => Some('の'),
        'l' | 'L' => Some('り'),
        ';' => Some('れ'),
        ':' => Some('け'),
        ']' => Some('む'),
        // Bottom row (Z../, Ro)
        'z' => Some('つ'),
        'x' | 'X' => Some('さ'),
        'c' | 'C' => Some('そ'),
        'v' | 'V' => Some('ひ'),
        'b' | 'B' => Some('こ'),
        'n' | 'N' => Some('み'),
        'm' | 'M' => Some('も'),
        ',' => Some('ね'),
        '.' => Some('る'),
        '/' => Some('め'),
        '_' | '\\' => Some('ろ'),
        _ => None,
    }
}

/// Combines a base kana character with a dakuten (`゛`/`\u{3099}`) or handakuten (`゜`/`\u{309A}`) mark.
pub fn combine_dakuten(prev: char, mark: char) -> Option<char> {
    match mark {
        '゛' | '\u{3099}' => match prev {
            // Hiragana
            'か' => Some('が'),
            'き' => Some('ぎ'),
            'く' => Some('ぐ'),
            'け' => Some('げ'),
            'こ' => Some('ご'),
            'さ' => Some('ざ'),
            'し' => Some('じ'),
            'す' => Some('ず'),
            'せ' => Some('ぜ'),
            'そ' => Some('ぞ'),
            'た' => Some('だ'),
            'ち' => Some('ぢ'),
            'つ' => Some('づ'),
            'て' => Some('で'),
            'と' => Some('ど'),
            'は' => Some('ば'),
            'ひ' => Some('び'),
            'ふ' => Some('ぶ'),
            'へ' => Some('べ'),
            'ほ' => Some('ぼ'),
            'う' => Some('ゔ'),
            'ゝ' => Some('ゞ'),
            // Katakana
            'カ' => Some('ガ'),
            'キ' => Some('ギ'),
            'ク' => Some('グ'),
            'ケ' => Some('ゲ'),
            'コ' => Some('ゴ'),
            'サ' => Some('ザ'),
            'シ' => Some('ジ'),
            'ス' => Some('ズ'),
            'セ' => Some('ゼ'),
            'ソ' => Some('ゾ'),
            'タ' => Some('ダ'),
            'チ' => Some('ヂ'),
            'ツ' => Some('ヅ'),
            'テ' => Some('デ'),
            'ト' => Some('ド'),
            'ハ' => Some('バ'),
            'ヒ' => Some('ビ'),
            'フ' => Some('ブ'),
            'ヘ' => Some('ベ'),
            'ホ' => Some('ボ'),
            'ウ' => Some('ヴ'),
            'ワ' => Some('ヷ'),
            'ヰ' => Some('ヸ'),
            'ヱ' => Some('ヹ'),
            'ヲ' => Some('ヺ'),
            'ヽ' => Some('ヾ'),
            _ => None,
        },
        '゜' | '\u{309A}' => match prev {
            // Hiragana
            'は' => Some('ぱ'),
            'ひ' => Some('ぴ'),
            'ふ' => Some('ぷ'),
            'へ' => Some('ぺ'),
            'ほ' => Some('ぽ'),
            // Katakana
            'ハ' => Some('パ'),
            'ヒ' => Some('ピ'),
            'フ' => Some('プ'),
            'ヘ' => Some('ペ'),
            'ホ' => Some('ポ'),
            _ => None,
        },
        _ => None,
    }
}

/// Converts Romaji to Hiragana for live `Composing` display.
///
/// Keeps a trailing lone `'n'` as `'n'` while typing (so typing `'n'` then `'a'` seamlessly
/// becomes `"な"`), while immediately converting `tte` -> `"って"`, `nn` -> `"ん"`, etc.
pub fn romaji_to_hiragana_best_effort(input: &str) -> String {
    convert_romaji_impl(input, false)
}

/// Converts Romaji to Hiragana when pressing `Space` / converting a completed preedit.
///
/// Resolves a trailing lone `'n'` to `'ん'` whenever the input contains standard kana/vowels
/// (e.g., `"imasen"` -> `"いません"`, `"nihon"` -> `"にほん"`), while preserving intentional
/// uppercase English tokens (`"Rustdekaku"` -> `"Rustでかく"`).
pub fn romaji_to_hiragana_for_convert(input: &str) -> String {
    convert_romaji_impl(input, true)
}

/// Converts Romaji to Hiragana under explicit forced Kana/Katakana mode (`F6`/`F7`/`F8`),
/// normalizing even all-uppercase / acronym runs (`"NIHONGO"` -> `"にほんご"`, `"API"` -> `"あぴ"`).
pub fn romaji_to_hiragana_forced(input: &str, resolve_trailing_n: bool) -> String {
    convert_romaji_impl(&input.to_ascii_lowercase(), resolve_trailing_n)
}

/// Returns `true` when `raw_input` is an all-lowercase consonant-only skeleton (`"nhng"`, `"rgt"`, `"kntw"`),
/// excluding standard SKK / Google Japanese Input `z`-prefix symbol shortcuts (`zh`/`zj`/`zk`/`zl`).
pub fn is_pure_consonant_skeleton(raw_input: &str) -> bool {
    let bytes = raw_input.as_bytes();
    if bytes.len() < 2 {
        return false;
    }
    if !bytes.iter().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    if matches!(raw_input, "nn" | "xn") || is_z_symbol_shortcut(raw_input) {
        return false;
    }
    // Only return `false` if the ENTIRE string is composed exclusively of `z`-symbol pairs (`zhzjzkzl`);
    // mixed consonant shorthand + `z`-arrow (`nhngzl` -> `日本語→`) stays `true` so `convert_shorthand_nbest`
    // converts both the shorthand word and the `z`-arrow!
    if bytes.len().is_multiple_of(2)
        && bytes
            .as_chunks::<2>()
            .0
            .iter()
            .all(|w| match_z_symbol(w[0] as char, w[1] as char).is_some())
    {
        return false;
    }
    !bytes
        .iter()
        .any(|&b| matches!(b, b'a' | b'i' | b'u' | b'e' | b'o'))
}

/// Returns `true` if `s` is an exact 2-byte `z`-prefix symbol shortcut (`zh`/`zj`/`zk`/`zl`/`z-`/`z.`/`z,`/`z/`/`z[`/`z]`).
#[inline]
pub fn is_z_symbol_shortcut(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 2 && match_z_symbol(b[0] as char, b[1] as char).is_some()
}

/// SKK / Google Japanese Input / Mozc 10 standard `z`-prefix arrow & symbol shortcuts:
/// - `zh` -> `←`, `zj` -> `↓`, `zk` -> `↑`, `zl` -> `→`
/// - `z[` -> `『`, `z]` -> `』`
/// - `z,` -> `‥`, `z.` -> `…`, `z/` -> `・`, `z-` -> `〜`
#[inline]
pub fn match_z_symbol(a: char, b: char) -> Option<&'static str> {
    if !a.eq_ignore_ascii_case(&'z') {
        return None;
    }
    match b.to_ascii_lowercase() {
        'h' => Some("←"),
        'j' => Some("↓"),
        'k' => Some("↑"),
        'l' => Some("→"),
        '[' => Some("『"),
        ']' => Some("』"),
        ',' => Some("‥"),
        '.' => Some("…"),
        '/' => Some("・"),
        '-' => Some("〜"),
        _ => None,
    }
}

/// Returns `true` when `raw_input` contains no uppercase English letters (i.e. not intentional
/// mixed-case identifiers like `"Rust"` or `"GitHub"`), yet `converted_yomi` still contains
/// leftover unparsed ASCII consonant letters (such as `"nhng"`, `"rgt"`, `"tkyo"`, `"argto"`, `"knnchwa"`).
pub fn has_unparsed_lowercase_consonants(raw_input: &str, converted_yomi: &str) -> bool {
    // Exclude inputs containing 2+ char uppercase acronyms ("IMEdekaku" -> "IMEでかく")
    if raw_input
        .as_bytes()
        .windows(2)
        .any(|w| w[0].is_ascii_uppercase() && w[1].is_ascii_uppercase())
    {
        return false;
    }
    if !raw_input.chars().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    converted_yomi.chars().any(|c| c.is_ascii_alphabetic())
}

fn convert_romaji_impl(input: &str, resolve_trailing_n: bool) -> String {
    convert_romaji_core(
        input,
        resolve_trailing_n,
        PunctuationStyle::ToutenKuten,
        &[],
        false,
    )
}

fn match_custom_rule<'a>(
    lower_chars: &[char],
    pos: usize,
    custom_rules: &'a [(String, String)],
) -> Option<(usize, &'a str)> {
    if custom_rules.is_empty() {
        return None;
    }
    let remaining = &lower_chars[pos..];
    let mut best: Option<(usize, &'a str)> = None;
    for (raw_key, val) in custom_rules {
        if raw_key.is_empty() || val.is_empty() {
            continue;
        }
        let key_chars: Vec<char> = raw_key.chars().collect();
        if key_chars.len() > remaining.len() {
            continue;
        }
        if best.is_some_and(|(best_len, _)| key_chars.len() <= best_len) {
            continue;
        }
        if key_chars
            .iter()
            .zip(remaining.iter())
            .all(|(kc, rc)| kc.to_ascii_lowercase() == *rc)
        {
            best = Some((key_chars.len(), val.as_str()));
        }
    }
    best
}

fn convert_romaji_core(
    input: &str,
    resolve_trailing_n: bool,
    punct: PunctuationStyle,
    custom_rules: &[(String, String)],
    expand_extra_symbols: bool,
) -> String {
    // Preserve intentional uppercase ASCII runs (e.g., "Rust", "GitHub", "IME") verbatim while
    // converting lowercase romaji runs into Hiragana.
    let chars: Vec<char> = input.chars().collect();
    let lower_chars: Vec<char> = chars.iter().map(|c| c.to_ascii_lowercase()).collect();

    let has_custom_match = !custom_rules.is_empty()
        && (0..lower_chars.len()).any(|idx| match_custom_rule(&lower_chars, idx, custom_rules).is_some());

    let has_any_lower_vowel_or_punct = has_custom_match
        || chars.iter().any(|&c| {
            (c.is_ascii_lowercase() && is_vowel(c))
                || matches!(
                    c,
                    '-' | '.' | ',' | '[' | ']' | '\'' | '?' | '!' | '/' | '~'
                )
                || (expand_extra_symbols && ascii_to_fullwidth_symbol(c).is_some())
        })
        || chars.windows(2).any(|w| {
            (w[0].eq_ignore_ascii_case(&'n') && w[1].eq_ignore_ascii_case(&'n'))
                || (w[0].eq_ignore_ascii_case(&'x') && w[1].eq_ignore_ascii_case(&'n'))
                || match_z_symbol(w[0], w[1]).is_some()
        });

    if !has_any_lower_vowel_or_punct {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len() * 3);
    let mut i = 0;

    while i < chars.len() {
        // Preserve 2+ letter uppercase acronyms (e.g., "IME", "API", "WSL", "GPU") verbatim,
        // while normalizing accidental single-letter Shift presses (e.g., "Kyouha" -> "きょうは").
        if chars[i].is_ascii_uppercase() && chars.get(i + 1).is_some_and(|c| c.is_ascii_uppercase())
        {
            while i < chars.len() && chars[i].is_ascii_uppercase() {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }

        // Longest-match custom romaji table rules take priority over built-in mappings.
        if let Some((consumed, replacement)) = match_custom_rule(&lower_chars, i, custom_rules) {
            out.push_str(replacement);
            i += consumed;
            continue;
        }

        let c0 = lower_chars[i];
        match c0 {
            '-' => {
                out.push('ー');
                i += 1;
                continue;
            }
            '.' => {
                out.push(punct.period());
                i += 1;
                continue;
            }
            ',' => {
                out.push(punct.comma());
                i += 1;
                continue;
            }
            '[' => {
                out.push('「');
                i += 1;
                continue;
            }
            ']' => {
                out.push('」');
                i += 1;
                continue;
            }
            '?' => {
                out.push('？');
                i += 1;
                continue;
            }
            '!' => {
                out.push('！');
                i += 1;
                continue;
            }
            '/' => {
                out.push('・');
                i += 1;
                continue;
            }
            '~' => {
                out.push('〜');
                i += 1;
                continue;
            }
            _ => {}
        }

        let at = |offset: usize| -> Option<char> {
            let idx = i + offset;
            let ch = *chars.get(idx)?;
            if ch.is_ascii_uppercase()
                && (chars.get(idx + 1).is_some_and(|n| n.is_ascii_uppercase())
                    || (idx > 0 && chars[idx - 1].is_ascii_uppercase()))
            {
                None
            } else {
                Some(ch.to_ascii_lowercase())
            }
        };

        if c0 == 'n' {
            if let Some(c1) = at(1) {
                if c1 == '\'' {
                    out.push('ん');
                    i += 2;
                    continue;
                }
                if c1 == 'n' {
                    // Explicit MS-IME / Google Japanese Input / ATOK greedy `nn` -> `'ん'`:
                    // Typing `nn` immediately commits `'ん'` (consuming both `'n'`s) so a following
                    // vowel or `'y'` cleanly becomes `あ/い/う/え/お/や/ゆ/よ` (`nna` -> `んあ`,
                    // `rennai` -> `れんあい`, `tannin` -> `たんいん`, `konnya` -> `こんや`), while
                    // `nnna` -> `んな` (`nn` -> `ん` + `na` -> `な`)!
                    out.push('ん');
                    i += 2;
                    continue;
                }
                if !is_vowel_or_y(c1) && c1.is_ascii_alphabetic() {
                    out.push('ん');
                    i += 1;
                    continue;
                }
            } else {
                if resolve_trailing_n {
                    out.push('ん');
                } else {
                    out.push('n');
                }
                i += 1;
                continue;
            }
        }

        if c0 == 't' && at(1) == Some('c') && at(2) == Some('h') {
            out.push('っ');
            i += 1;
            continue;
        }

        if c0.is_ascii_alphabetic() && !is_vowel(c0) && c0 != 'n' && at(1) == Some(c0) {
            out.push('っ');
            i += 1;
            continue;
        }

        if let (Some(c1), Some(c2), Some(c3)) = (at(1), at(2), at(3))
            && let Some(kana) = match_4(c0, c1, c2, c3)
        {
            out.push_str(kana);
            i += 4;
            continue;
        }

        if let (Some(c1), Some(c2)) = (at(1), at(2))
            && let Some(kana) = match_3(c0, c1, c2)
        {
            out.push_str(kana);
            i += 3;
            continue;
        }

        if let Some(c1) = at(1)
            && let Some(kana) = match_2(c0, c1)
        {
            out.push_str(kana);
            i += 2;
            continue;
        }

        if let Some(kana) = match_1(c0) {
            out.push_str(kana);
            i += 1;
            continue;
        }

        if expand_extra_symbols
            && let Some(fw) = ascii_to_fullwidth_symbol(chars[i])
        {
            out.push(fw);
            i += 1;
            continue;
        }

        out.push(c0);
        i += 1;
    }

    out
}

pub fn hiragana_to_katakana(input: &str) -> String {
    input
        .chars()
        .map(|c| {
            let code = c as u32;
            if (0x3041..=0x3096).contains(&code) {
                char::from_u32(code + 0x60).unwrap_or(c)
            } else {
                c
            }
        })
        .collect()
}

/// Projects a Hiragana reading chunk back into canonical Hepburn Romaji so `Galois-03a`
/// can score arbitrary sub-clause windows of long multi-clause inputs in-distribution.
pub fn hiragana_to_canonical_romaji(hira: &str) -> String {
    let chars: Vec<char> = hira.chars().collect();
    let mut out = String::with_capacity(chars.len() * 2);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == 'っ' {
            if let Some(&next_c) = chars.get(i + 1) {
                let next_rom = single_kana_romaji(next_c);
                if let Some(first_ch) = next_rom.chars().next()
                    && first_ch.is_ascii_alphabetic()
                    && !is_vowel(first_ch)
                {
                    out.push(first_ch);
                    i += 1;
                    continue;
                }
            }
            out.push_str("xtu");
            i += 1;
            continue;
        }

        if let Some(&next_c) = chars.get(i + 1)
            && let Some(digraph) = digraph_kana_romaji(c, next_c)
        {
            out.push_str(digraph);
            i += 2;
            continue;
        }

        if c == 'ん' {
            if let Some(&next_c) = chars.get(i + 1) {
                let next_rom = single_kana_romaji(next_c);
                if let Some(first_ch) = next_rom.chars().next() {
                    if is_vowel(first_ch) || first_ch == 'y' || first_ch == 'n' {
                        out.push_str("nn");
                    } else {
                        out.push('n');
                    }
                    i += 1;
                    continue;
                }
            }
            out.push_str("nn");
            i += 1;
            continue;
        }

        let rom = single_kana_romaji(c);
        if !rom.is_empty() {
            out.push_str(rom);
        } else {
            out.push(c);
        }
        i += 1;
    }
    out
}

fn digraph_kana_romaji(a: char, b: char) -> Option<&'static str> {
    match (a, b) {
        ('き', 'ゃ') => Some("kya"),
        ('き', 'ゅ') => Some("kyu"),
        ('き', 'ょ') => Some("kyo"),
        ('ぎ', 'ゃ') => Some("gya"),
        ('ぎ', 'ゅ') => Some("gyu"),
        ('ぎ', 'ょ') => Some("gyo"),
        ('し', 'ゃ') => Some("sha"),
        ('し', 'ゅ') => Some("shu"),
        ('し', 'ぇ') => Some("she"),
        ('し', 'ょ') => Some("sho"),
        ('じ', 'ゃ') => Some("ja"),
        ('じ', 'ゅ') => Some("ju"),
        ('じ', 'ぇ') => Some("je"),
        ('じ', 'ょ') => Some("jo"),
        ('ち', 'ゃ') => Some("cha"),
        ('ち', 'ゅ') => Some("chu"),
        ('ち', 'ぇ') => Some("che"),
        ('ち', 'ょ') => Some("cho"),
        ('に', 'ゃ') => Some("nya"),
        ('に', 'ゅ') => Some("nyu"),
        ('に', 'ょ') => Some("nyo"),
        ('ひ', 'ゃ') => Some("hya"),
        ('ひ', 'ゅ') => Some("hyu"),
        ('ひ', 'ょ') => Some("hyo"),
        ('び', 'ゃ') => Some("bya"),
        ('び', 'ゅ') => Some("byu"),
        ('び', 'ょ') => Some("byo"),
        ('ぴ', 'ゃ') => Some("pya"),
        ('ぴ', 'ゅ') => Some("pyu"),
        ('ぴ', 'ょ') => Some("pyo"),
        ('み', 'ゃ') => Some("mya"),
        ('み', 'ゅ') => Some("myu"),
        ('み', 'ょ') => Some("myo"),
        ('り', 'ゃ') => Some("rya"),
        ('り', 'ゅ') => Some("ryu"),
        ('り', 'ょ') => Some("ryo"),
        ('て', 'ぃ') => Some("thi"),
        ('て', 'ゃ') => Some("tha"),
        ('て', 'ゅ') => Some("thu"),
        ('て', 'ぇ') => Some("the"),
        ('て', 'ょ') => Some("tho"),
        ('で', 'ぃ') => Some("dhi"),
        ('で', 'ゃ') => Some("dha"),
        ('で', 'ゅ') => Some("dhu"),
        ('で', 'ぇ') => Some("dhe"),
        ('で', 'ょ') => Some("dho"),
        ('ふ', 'ぁ') => Some("fa"),
        ('ふ', 'ぃ') => Some("fi"),
        ('ふ', 'ぇ') => Some("fe"),
        ('ふ', 'ぉ') => Some("fo"),
        ('ふ', 'ゃ') => Some("fya"),
        ('ふ', 'ゅ') => Some("fyu"),
        ('ふ', 'ょ') => Some("fyo"),
        ('う', 'ぁ') => Some("wha"),
        ('う', 'ぃ') => Some("wi"),
        ('う', 'ぇ') => Some("we"),
        ('う', 'ぉ') => Some("who"),
        ('ゔ', 'ぁ') => Some("va"),
        ('ゔ', 'ぃ') => Some("vi"),
        ('ゔ', 'ぇ') => Some("ve"),
        ('ゔ', 'ぉ') => Some("vo"),
        ('ゔ', 'ゃ') => Some("vya"),
        ('ゔ', 'ゅ') => Some("vyu"),
        ('ゔ', 'ょ') => Some("vyo"),
        ('つ', 'ぁ') => Some("tsa"),
        ('つ', 'ぃ') => Some("tsi"),
        ('つ', 'ぇ') => Some("tse"),
        ('つ', 'ぉ') => Some("tso"),
        ('と', 'ぁ') => Some("twa"),
        ('と', 'ぃ') => Some("twi"),
        ('と', 'ぅ') => Some("twu"),
        ('と', 'ぇ') => Some("twe"),
        ('と', 'ぉ') => Some("two"),
        ('ど', 'ぁ') => Some("dwa"),
        ('ど', 'ぃ') => Some("dwi"),
        ('ど', 'ぅ') => Some("dwu"),
        ('ど', 'ぇ') => Some("dwe"),
        ('ど', 'ぉ') => Some("dwo"),
        ('く', 'ぁ') => Some("qwa"),
        ('く', 'ぃ') => Some("qwi"),
        ('く', 'ぅ') => Some("qwu"),
        ('く', 'ぇ') => Some("qwe"),
        ('く', 'ぉ') => Some("qwo"),
        ('く', 'ゃ') => Some("qya"),
        ('く', 'ゅ') => Some("qyu"),
        ('く', 'ょ') => Some("qyo"),
        ('ぐ', 'ぁ') => Some("gwa"),
        ('ぐ', 'ぃ') => Some("gwi"),
        ('ぐ', 'ぅ') => Some("gwu"),
        ('ぐ', 'ぇ') => Some("gwe"),
        ('ぐ', 'ぉ') => Some("gwo"),
        ('す', 'ぁ') => Some("swa"),
        ('す', 'ぃ') => Some("swi"),
        ('す', 'ぅ') => Some("swu"),
        ('す', 'ぇ') => Some("swe"),
        ('す', 'ぉ') => Some("swo"),
        _ => None,
    }
}

fn single_kana_romaji(c: char) -> &'static str {
    match c {
        'あ' => "a",
        'い' => "i",
        'う' => "u",
        'え' => "e",
        'お' => "o",
        'か' => "ka",
        'き' => "ki",
        'く' => "ku",
        'け' => "ke",
        'こ' => "ko",
        'が' => "ga",
        'ぎ' => "gi",
        'ぐ' => "gu",
        'げ' => "ge",
        'ご' => "go",
        'さ' => "sa",
        'し' => "shi",
        'す' => "su",
        'せ' => "se",
        'そ' => "so",
        'ざ' => "za",
        'じ' => "ji",
        'ず' => "zu",
        'ぜ' => "ze",
        'ぞ' => "zo",
        'た' => "ta",
        'ち' => "chi",
        'つ' => "tsu",
        'て' => "te",
        'と' => "to",
        'だ' => "da",
        'ぢ' => "di",
        'づ' => "du",
        'で' => "de",
        'ど' => "do",
        'な' => "na",
        'に' => "ni",
        'ぬ' => "nu",
        'ね' => "ne",
        'の' => "no",
        'は' => "ha",
        'ひ' => "hi",
        'ふ' => "fu",
        'へ' => "he",
        'ほ' => "ho",
        'ば' => "ba",
        'び' => "bi",
        'ぶ' => "bu",
        'べ' => "be",
        'ぼ' => "bo",
        'ぱ' => "pa",
        'ぴ' => "pi",
        'ぷ' => "pu",
        'ぺ' => "pe",
        'ぽ' => "po",
        'ま' => "ma",
        'み' => "mi",
        'む' => "mu",
        'め' => "me",
        'も' => "mo",
        'や' => "ya",
        'ゆ' => "yu",
        'よ' => "yo",
        'ら' => "ra",
        'り' => "ri",
        'る' => "ru",
        'れ' => "re",
        'ろ' => "ro",
        'わ' => "wa",
        'ゐ' => "wyi",
        'ゑ' => "wye",
        'を' => "wo",
        'ん' => "n",
        'ー' => "-",
        '。' => ".",
        '、' => ",",
        '←' => "←",
        '↓' => "↓",
        '↑' => "↑",
        '→' => "→",
        '『' => "『",
        '』' => "』",
        '‥' => "‥",
        '…' => "…",
        '・' => "・",
        '〜' => "〜",
        'ぁ' => "xa",
        'ぃ' => "xi",
        'ぅ' => "xu",
        'ぇ' => "xe",
        'ぉ' => "xo",
        'ゃ' => "xya",
        'ゅ' => "xyu",
        'ょ' => "xyo",
        'ゎ' => "xwa",
        'ヵ' => "xka",
        'ヶ' => "xke",
        'ゔ' => "vu",
        _ => "",
    }
}

#[inline]
fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o')
}

#[inline]
fn is_vowel_or_y(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o' | 'y')
}

fn match_4(a: char, b: char, c: char, d: char) -> Option<&'static str> {
    match (a, b, c, d) {
        ('x', 't', 's', 'u') | ('l', 't', 's', 'u') => Some("っ"),
        _ => None,
    }
}

fn match_3(a: char, b: char, c: char) -> Option<&'static str> {
    match (a, b, c) {
        ('s', 'h', 'a') | ('s', 'y', 'a') => Some("しゃ"),
        ('s', 'h', 'i') => Some("し"),
        ('s', 'h', 'u') | ('s', 'y', 'u') => Some("しゅ"),
        ('s', 'h', 'e') | ('s', 'y', 'e') => Some("しぇ"),
        ('s', 'h', 'o') | ('s', 'y', 'o') => Some("しょ"),
        ('c', 'h', 'a') | ('t', 'y', 'a') | ('c', 'y', 'a') => Some("ちゃ"),
        ('c', 'h', 'i') => Some("ち"),
        ('c', 'h', 'u') | ('t', 'y', 'u') | ('c', 'y', 'u') => Some("ちゅ"),
        ('c', 'h', 'e') | ('t', 'y', 'e') | ('c', 'y', 'e') => Some("ちぇ"),
        ('c', 'h', 'o') | ('t', 'y', 'o') | ('c', 'y', 'o') => Some("ちょ"),
        ('t', 's', 'u') => Some("つ"),
        ('t', 's', 'a') => Some("つぁ"),
        ('t', 's', 'i') => Some("つぃ"),
        ('t', 's', 'e') => Some("つぇ"),
        ('t', 's', 'o') => Some("つぉ"),
        ('t', 'h', 'a') => Some("てゃ"),
        ('t', 'h', 'i') => Some("てぃ"),
        ('t', 'h', 'u') => Some("てゅ"),
        ('t', 'h', 'e') => Some("てぇ"),
        ('t', 'h', 'o') => Some("てょ"),
        ('t', 'w', 'a') => Some("とぁ"),
        ('t', 'w', 'i') => Some("とぃ"),
        ('t', 'w', 'u') => Some("とぅ"),
        ('t', 'w', 'e') => Some("とぇ"),
        ('t', 'w', 'o') => Some("とぉ"),
        ('d', 'w', 'a') => Some("どぁ"),
        ('d', 'w', 'i') => Some("どぃ"),
        ('d', 'w', 'u') => Some("どぅ"),
        ('d', 'w', 'e') => Some("どぇ"),
        ('d', 'w', 'o') => Some("どぉ"),
        ('k', 'w', 'a') => Some("くぁ"),
        ('k', 'w', 'i') => Some("くぃ"),
        ('k', 'w', 'e') => Some("くぇ"),
        ('k', 'w', 'o') => Some("くぉ"),
        ('g', 'w', 'a') => Some("ぐぁ"),
        ('g', 'w', 'i') => Some("ぐぃ"),
        ('g', 'w', 'u') => Some("ぐぅ"),
        ('g', 'w', 'e') => Some("ぐぇ"),
        ('g', 'w', 'o') => Some("ぐぉ"),
        ('q', 'w', 'a') => Some("くぁ"),
        ('q', 'w', 'i') => Some("くぃ"),
        ('q', 'w', 'u') => Some("くぅ"),
        ('q', 'w', 'e') => Some("くぇ"),
        ('q', 'w', 'o') => Some("くぉ"),
        ('q', 'y', 'a') => Some("くゃ"),
        ('q', 'y', 'u') => Some("くゅ"),
        ('q', 'y', 'o') => Some("くょ"),
        ('s', 'w', 'a') => Some("すぁ"),
        ('s', 'w', 'i') => Some("すぃ"),
        ('s', 'w', 'u') => Some("すぅ"),
        ('s', 'w', 'e') => Some("すぇ"),
        ('s', 'w', 'o') => Some("すぉ"),
        ('k', 'y', 'a') => Some("きゃ"),
        ('k', 'y', 'i') => Some("きぃ"),
        ('k', 'y', 'u') => Some("きゅ"),
        ('k', 'y', 'e') => Some("きぇ"),
        ('k', 'y', 'o') => Some("きょ"),
        ('g', 'y', 'a') => Some("ぎゃ"),
        ('g', 'y', 'i') => Some("ぎぃ"),
        ('g', 'y', 'u') => Some("ぎゅ"),
        ('g', 'y', 'e') => Some("ぎぇ"),
        ('g', 'y', 'o') => Some("ぎょ"),
        ('z', 'y', 'a') | ('j', 'y', 'a') => Some("じゃ"),
        ('z', 'y', 'i') | ('j', 'y', 'i') => Some("じぃ"),
        ('z', 'y', 'u') | ('j', 'y', 'u') => Some("じゅ"),
        ('z', 'y', 'e') | ('j', 'y', 'e') => Some("じぇ"),
        ('z', 'y', 'o') | ('j', 'y', 'o') => Some("じょ"),
        ('d', 'y', 'a') => Some("ぢゃ"),
        ('d', 'y', 'i') => Some("ぢぃ"),
        ('d', 'y', 'u') => Some("ぢゅ"),
        ('d', 'y', 'e') => Some("ぢぇ"),
        ('d', 'y', 'o') => Some("ぢょ"),
        ('d', 'h', 'a') => Some("でゃ"),
        ('d', 'h', 'i') => Some("でぃ"),
        ('d', 'h', 'u') => Some("でゅ"),
        ('d', 'h', 'e') => Some("でぇ"),
        ('d', 'h', 'o') => Some("でょ"),
        ('n', 'y', 'a') => Some("にゃ"),
        ('n', 'y', 'i') => Some("にぃ"),
        ('n', 'y', 'u') => Some("にゅ"),
        ('n', 'y', 'e') => Some("にぇ"),
        ('n', 'y', 'o') => Some("にょ"),
        ('h', 'y', 'a') => Some("ひゃ"),
        ('h', 'y', 'i') => Some("ひぃ"),
        ('h', 'y', 'u') => Some("ひゅ"),
        ('h', 'y', 'e') => Some("ひぇ"),
        ('h', 'y', 'o') => Some("ひょ"),
        ('b', 'y', 'a') => Some("びゃ"),
        ('b', 'y', 'i') => Some("びぃ"),
        ('b', 'y', 'u') => Some("びゅ"),
        ('b', 'y', 'e') => Some("びぇ"),
        ('b', 'y', 'o') => Some("びょ"),
        ('p', 'y', 'a') => Some("ぴゃ"),
        ('p', 'y', 'i') => Some("ぴぃ"),
        ('p', 'y', 'u') => Some("ぴゅ"),
        ('p', 'y', 'e') => Some("ぴぇ"),
        ('p', 'y', 'o') => Some("ぴょ"),
        ('m', 'y', 'a') => Some("みゃ"),
        ('m', 'y', 'i') => Some("みぃ"),
        ('m', 'y', 'u') => Some("みゅ"),
        ('m', 'y', 'e') => Some("みぇ"),
        ('m', 'y', 'o') => Some("みょ"),
        ('r', 'y', 'a') => Some("りゃ"),
        ('r', 'y', 'i') => Some("りぃ"),
        ('r', 'y', 'u') => Some("りゅ"),
        ('r', 'y', 'e') => Some("りぇ"),
        ('r', 'y', 'o') => Some("りょ"),
        ('f', 'y', 'a') => Some("ふゃ"),
        ('f', 'y', 'i') => Some("ふぃ"),
        ('f', 'y', 'u') => Some("ふゅ"),
        ('f', 'y', 'e') => Some("ふぇ"),
        ('f', 'y', 'o') => Some("ふょ"),
        ('v', 'y', 'a') => Some("ゔゃ"),
        ('v', 'y', 'i') => Some("ゔぃ"),
        ('v', 'y', 'u') => Some("ゔゅ"),
        ('v', 'y', 'e') => Some("ゔぇ"),
        ('v', 'y', 'o') => Some("ゔょ"),
        ('w', 'h', 'a') => Some("うぁ"),
        ('w', 'h', 'i') => Some("うぃ"),
        ('w', 'h', 'u') => Some("う"),
        ('w', 'h', 'e') => Some("うぇ"),
        ('w', 'h', 'o') => Some("うぉ"),
        ('w', 'y', 'i') => Some("ゐ"),
        ('w', 'y', 'e') => Some("ゑ"),
        ('x', 't', 'u') | ('l', 't', 'u') => Some("っ"),
        ('x', 'y', 'a') | ('l', 'y', 'a') => Some("ゃ"),
        ('x', 'y', 'u') | ('l', 'y', 'u') => Some("ゅ"),
        ('x', 'y', 'o') | ('l', 'y', 'o') => Some("ょ"),
        ('x', 'w', 'a') | ('l', 'w', 'a') => Some("ゎ"),
        ('x', 'k', 'a') | ('l', 'k', 'a') => Some("ヵ"),
        ('x', 'k', 'e') | ('l', 'k', 'e') => Some("ヶ"),
        _ => None,
    }
}

fn match_2(a: char, b: char) -> Option<&'static str> {
    if let Some(sym) = match_z_symbol(a, b) {
        return Some(sym);
    }
    match (a, b) {
        ('k', 'a') | ('c', 'a') => Some("か"),
        ('k', 'i') => Some("き"),
        ('k', 'u') | ('c', 'u') | ('q', 'u') => Some("く"),
        ('k', 'e') => Some("け"),
        ('k', 'o') | ('c', 'o') => Some("こ"),
        ('q', 'a') => Some("くぁ"),
        ('q', 'i') => Some("くぃ"),
        ('q', 'e') => Some("くぇ"),
        ('q', 'o') => Some("くぉ"),
        ('g', 'a') => Some("が"),
        ('g', 'i') => Some("ぎ"),
        ('g', 'u') => Some("ぐ"),
        ('g', 'e') => Some("げ"),
        ('g', 'o') => Some("ご"),
        ('s', 'a') => Some("さ"),
        ('s', 'i') | ('c', 'i') => Some("し"),
        ('s', 'u') => Some("す"),
        ('s', 'e') | ('c', 'e') => Some("せ"),
        ('s', 'o') => Some("そ"),
        ('z', 'a') => Some("ざ"),
        ('z', 'i') | ('j', 'i') => Some("じ"),
        ('z', 'u') => Some("ず"),
        ('z', 'e') => Some("ぜ"),
        ('z', 'o') => Some("ぞ"),
        ('j', 'a') => Some("じゃ"),
        ('j', 'u') => Some("じゅ"),
        ('j', 'e') => Some("じぇ"),
        ('j', 'o') => Some("じょ"),
        ('t', 'a') => Some("た"),
        ('t', 'i') => Some("ち"),
        ('t', 'u') => Some("つ"),
        ('t', 'e') => Some("て"),
        ('t', 'o') => Some("と"),
        ('d', 'a') => Some("だ"),
        ('d', 'i') => Some("ぢ"),
        ('d', 'u') => Some("づ"),
        ('d', 'e') => Some("で"),
        ('d', 'o') => Some("ど"),
        ('n', 'a') => Some("な"),
        ('n', 'i') => Some("に"),
        ('n', 'u') => Some("ぬ"),
        ('n', 'e') => Some("ね"),
        ('n', 'o') => Some("no_placeholder_never"),
        ('h', 'a') => Some("は"),
        ('h', 'i') => Some("ひ"),
        ('h', 'u') | ('f', 'u') => Some("ふ"),
        ('h', 'e') => Some("へ"),
        ('h', 'o') => Some("ほ"),
        ('f', 'a') => Some("ふぁ"),
        ('f', 'i') => Some("ふぃ"),
        ('f', 'e') => Some("ふぇ"),
        ('f', 'o') => Some("ふぉ"),
        ('b', 'a') => Some("ば"),
        ('b', 'i') => Some("び"),
        ('b', 'u') => Some("ぶ"),
        ('b', 'e') => Some("べ"),
        ('b', 'o') => Some("ぼ"),
        ('p', 'a') => Some("ぱ"),
        ('p', 'i') => Some("ぴ"),
        ('p', 'u') => Some("ぷ"),
        ('p', 'e') => Some("ぺ"),
        ('p', 'o') => Some("ぽ"),
        ('m', 'a') => Some("ま"),
        ('m', 'i') => Some("み"),
        ('m', 'u') => Some("む"),
        ('m', 'e') => Some("め"),
        ('m', 'o') => Some("も"),
        ('y', 'a') => Some("や"),
        ('y', 'u') => Some("ゆ"),
        ('y', 'o') => Some("よ"),
        ('r', 'a') => Some("ら"),
        ('r', 'i') => Some("り"),
        ('r', 'u') => Some("る"),
        ('r', 'e') => Some("れ"),
        ('r', 'o') => Some("ろ"),
        ('w', 'a') => Some("わ"),
        ('w', 'i') => Some("うぃ"),
        ('w', 'e') => Some("うぇ"),
        ('w', 'o') => Some("を"),
        ('v', 'a') => Some("ゔぁ"),
        ('v', 'i') => Some("ゔぃ"),
        ('v', 'u') => Some("ゔ"),
        ('v', 'e') => Some("ゔぇ"),
        ('v', 'o') => Some("ゔぉ"),
        ('x', 'a') | ('l', 'a') => Some("ぁ"),
        ('x', 'i') | ('l', 'i') => Some("ぃ"),
        ('x', 'u') | ('l', 'u') => Some("ぅ"),
        ('x', 'e') | ('l', 'e') => Some("ぇ"),
        ('x', 'o') | ('l', 'o') => Some("ぉ"),
        ('x', 'n') => Some("ん"),
        ('x', 'w') => None,
        _ => None,
    }
    .map(|s| {
        if s == "no_placeholder_never" {
            "の"
        } else {
            s
        }
    })
}

fn match_1(c: char) -> Option<&'static str> {
    match c {
        'a' => Some("あ"),
        'i' => Some("い"),
        'u' => Some("う"),
        'e' => Some("え"),
        'o' => Some("お"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_konnnichiha_and_katakana() {
        let hira = romaji_to_hiragana_best_effort("konnnichiha");
        assert_eq!(hira, "こんにちは");
        assert_eq!(hiragana_to_katakana(&hira), "コンニチハ");
    }

    #[test]
    fn converts_hepburn_and_kunrei_variants() {
        assert_eq!(romaji_to_hiragana_best_effort("shichi"), "しち");
        assert_eq!(romaji_to_hiragana_best_effort("siti"), "しち");
        assert_eq!(romaji_to_hiragana_best_effort("tsuki"), "つき");
        assert_eq!(romaji_to_hiragana_best_effort("tuki"), "つき");
        assert_eq!(romaji_to_hiragana_best_effort("tte"), "って");
        assert_eq!(romaji_to_hiragana_for_convert("imasen"), "いません");
    }

    #[test]
    fn converts_geminate_and_nasal() {
        assert_eq!(romaji_to_hiragana_best_effort("gakkou"), "がっこう");
        assert_eq!(romaji_to_hiragana_best_effort("matcha"), "まっちゃ");
        assert_eq!(romaji_to_hiragana_best_effort("sanpo"), "さんぽ");
        assert_eq!(romaji_to_hiragana_best_effort("kon'ya"), "こんや");
    }

    #[test]
    fn preserves_consonant_skeleton() {
        assert_eq!(romaji_to_hiragana_best_effort("kntw"), "kntw");
        assert!(is_pure_consonant_skeleton("nhng"));
        assert!(!is_pure_consonant_skeleton("tte"));
        assert!(!is_pure_consonant_skeleton("tannni"));
    }

    #[test]
    fn canonical_romaji_roundtrip() {
        let yomi = "いったことのないことまでいってくるのとたんにせいどがわるいれんあいたんいん";
        let rom = hiragana_to_canonical_romaji(yomi);
        assert_eq!(romaji_to_hiragana_for_convert(&rom), yomi);
    }

    #[test]
    fn converts_skk_mozc_z_arrow_and_symbol_shortcuts() {
        assert_eq!(romaji_to_hiragana_best_effort("zh"), "←");
        assert_eq!(romaji_to_hiragana_best_effort("zj"), "↓");
        assert_eq!(romaji_to_hiragana_best_effort("zk"), "↑");
        assert_eq!(romaji_to_hiragana_best_effort("zl"), "→");
        assert_eq!(romaji_to_hiragana_best_effort("z["), "『");
        assert_eq!(romaji_to_hiragana_best_effort("z]"), "』");
        assert_eq!(romaji_to_hiragana_best_effort("z,"), "‥");
        assert_eq!(romaji_to_hiragana_best_effort("z."), "…");
        assert_eq!(romaji_to_hiragana_best_effort("z/"), "・");
        assert_eq!(romaji_to_hiragana_best_effort("z-"), "〜");
        assert_eq!(
            romaji_to_hiragana_best_effort("migizlhidarizh"),
            "みぎ→ひだり←"
        );
        assert!(!is_pure_consonant_skeleton("zl"));
        assert!(!is_pure_consonant_skeleton("zhzjzkzl"));
    }

    #[test]
    fn converts_xn_and_greedy_nn_followed_by_vowels_or_n() {
        // `xn` explicitly commits `'ん'` regardless of what follows (`xna` -> `んあ`, `xnn` -> `んn`/`んん`)
        assert_eq!(romaji_to_hiragana_best_effort("xn"), "ん");
        assert_eq!(romaji_to_hiragana_best_effort("xna"), "んあ");
        assert_eq!(romaji_to_hiragana_best_effort("xni"), "んい");
        assert_eq!(romaji_to_hiragana_best_effort("xnu"), "んう");
        assert_eq!(romaji_to_hiragana_best_effort("xne"), "んえ");
        assert_eq!(romaji_to_hiragana_best_effort("xno"), "んお");
        assert_eq!(romaji_to_hiragana_best_effort("xnya"), "んや");
        assert_eq!(romaji_to_hiragana_best_effort("rexnai"), "れんあい");
        assert!(!is_pure_consonant_skeleton("xn"));

        // `nn` greedily commits `'ん'` (2 chars) so following `a/i/u/e/o/y` becomes `あ/い/う/え/お/や..`
        // and `nnn` + `a/i/u/e/o` becomes `んな/んに/んぬ/んね/んの`!
        assert_eq!(romaji_to_hiragana_best_effort("nn"), "ん");
        assert_eq!(romaji_to_hiragana_best_effort("nna"), "んあ");
        assert_eq!(romaji_to_hiragana_best_effort("nni"), "んい");
        assert_eq!(romaji_to_hiragana_best_effort("nnu"), "んう");
        assert_eq!(romaji_to_hiragana_best_effort("nne"), "んえ");
        assert_eq!(romaji_to_hiragana_best_effort("nno"), "んお");
        assert_eq!(romaji_to_hiragana_best_effort("nnya"), "んや");
        assert_eq!(romaji_to_hiragana_best_effort("rennai"), "れんあい");
        assert_eq!(romaji_to_hiragana_for_convert("tannin"), "たんいん");
        assert_eq!(romaji_to_hiragana_best_effort("konnya"), "こんや");
        assert_eq!(romaji_to_hiragana_best_effort("nnna"), "んな");
        assert_eq!(romaji_to_hiragana_best_effort("konnnichiha"), "こんにちは");
        assert_eq!(romaji_to_hiragana_best_effort("annnai"), "あんない");
    }

    #[test]
    fn converts_extended_romaji_and_reverse_roundtrip() {
        let cases = [
            ("wyi", "ゐ"),
            ("wye", "ゑ"),
            ("xka", "ヵ"),
            ("lka", "ヵ"),
            ("xke", "ヶ"),
            ("lke", "ヶ"),
            ("whu", "う"),
            ("fyi", "ふぃ"),
            ("fye", "ふぇ"),
            ("vyi", "ゔぃ"),
            ("vye", "ゔぇ"),
            ("qwa", "くぁ"),
            ("qwi", "くぃ"),
            ("qwu", "くぅ"),
            ("qwe", "くぇ"),
            ("qwo", "くぉ"),
            ("qya", "くゃ"),
            ("qyu", "くゅ"),
            ("qyo", "くょ"),
            ("twa", "とぁ"),
            ("twi", "とぃ"),
            ("twe", "とぇ"),
            ("two", "とぉ"),
            ("dwa", "どぁ"),
            ("dwi", "どぃ"),
            ("dwe", "どぇ"),
            ("dwo", "どぉ"),
            ("kwi", "くぃ"),
            ("kwe", "くぇ"),
            ("kwo", "くぉ"),
            ("gwi", "ぐぃ"),
            ("gwu", "ぐぅ"),
            ("gwe", "ぐぇ"),
            ("gwo", "ぐぉ"),
            ("swa", "すぁ"),
            ("swi", "すぃ"),
            ("swu", "すぅ"),
            ("swe", "すぇ"),
            ("swo", "すぉ"),
        ];
        for (rom, expected) in cases {
            assert_eq!(
                romaji_to_hiragana_for_convert(rom),
                expected,
                "failed for `{rom}`"
            );
        }

        for kana in [
            "ゐ", "ゑ", "ヵ", "ヶ", "ゎ", "うぃ", "うぇ", "ゔぁ", "ゔぃ", "ゔ", "ゔぇ", "ゔぉ",
        ] {
            let rom = hiragana_to_canonical_romaji(kana);
            assert_eq!(
                romaji_to_hiragana_for_convert(&rom),
                kana,
                "roundtrip failed for `{kana}` via `{rom}`"
            );
        }
    }

    #[test]
    fn punctuation_styles_custom_rules_and_fullwidth_symbols() {
        assert_eq!(
            romaji_to_hiragana_with_options("a,b.", true, PunctuationStyle::ToutenKuten, &[]),
            "あ、b。"
        );
        assert_eq!(
            romaji_to_hiragana_with_options("a,i.", true, PunctuationStyle::CommaPeriod, &[]),
            "あ，い．"
        );
        assert_eq!(
            romaji_to_hiragana_with_options("a,i.", true, PunctuationStyle::ToutenPeriod, &[]),
            "あ、い．"
        );
        assert_eq!(
            romaji_to_hiragana_with_options("a,i.", true, PunctuationStyle::CommaKuten, &[]),
            "あ，い。"
        );
        // Existing best_effort / for_convert keep legacy symbol behavior
        assert_eq!(romaji_to_hiragana_best_effort("(a)"), "(あ)");
        // New options function expands extra fullwidth symbols while keeping `n'` -> `ん`
        assert_eq!(
            romaji_to_hiragana_with_options("(kon'ya)+1=2", true, PunctuationStyle::ToutenKuten, &[]),
            "（こんや）＋1＝2"
        );
        assert_eq!(
            fullwidth_symbol_variants("(a)"),
            vec!["（a）"]
        );
        assert!(fullwidth_symbol_variants("hello").is_empty());

        let tsv = "\u{FEFF}# AZIK sample\n;\tん\nkd\tこん\nkda\tこんだ\n";
        let table = CustomRomajiTable::from_tsv(tsv);
        assert_eq!(table.len(), 3);
        assert_eq!(
            romaji_to_hiragana_with_options("kda;kd", true, PunctuationStyle::ToutenKuten, table.rules()),
            "こんだんこん"
        );
    }

    #[test]
    fn jis_kana_layout_and_dakuten_combine() {
        assert_eq!(jis_kana_from_ascii_key('1', false), Some('ぬ'));
        assert_eq!(jis_kana_from_ascii_key('q', false), Some('た'));
        assert_eq!(jis_kana_from_ascii_key('a', false), Some('ち'));
        assert_eq!(jis_kana_from_ascii_key('e', false), Some('い'));
        assert_eq!(jis_kana_from_ascii_key('e', true), Some('ぃ'));
        assert_eq!(jis_kana_from_ascii_key('z', false), Some('つ'));
        assert_eq!(jis_kana_from_ascii_key('z', true), Some('っ'));
        assert_eq!(jis_kana_from_ascii_key('0', true), Some('を'));
        assert_eq!(jis_kana_from_ascii_key('@', false), Some('゛'));
        assert_eq!(jis_kana_from_ascii_key('[', false), Some('゜'));
        assert_eq!(jis_kana_from_ascii_key('_', false), Some('ろ'));

        assert_eq!(combine_dakuten('か', '゛'), Some('が'));
        assert_eq!(combine_dakuten('は', '゜'), Some('ぱ'));
        assert_eq!(combine_dakuten('う', '゛'), Some('ゔ'));
        assert_eq!(combine_dakuten('カ', '゛'), Some('ガ'));
        assert_eq!(combine_dakuten('ハ', '゜'), Some('パ'));
        assert_eq!(combine_dakuten('ウ', '゛'), Some('ヴ'));
        assert_eq!(combine_dakuten('あ', '゛'), None);
    }
}
