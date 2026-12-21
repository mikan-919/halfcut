//! Deterministic Kunrei/Hepburn romaji-to-hiragana, hiragana-to-katakana,
//! canonical romaji projection, and consonant-shorthand classification with zero dependencies.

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
    // Preserve intentional uppercase ASCII runs (e.g., "Rust", "GitHub", "IME") verbatim while
    // converting lowercase romaji runs into Hiragana.
    let chars: Vec<char> = input.chars().collect();
    let has_any_lower_vowel_or_punct = chars.iter().any(|&c| {
        (c.is_ascii_lowercase() && is_vowel(c))
            || matches!(
                c,
                '-' | '.' | ',' | '[' | ']' | '\'' | '?' | '!' | '/' | '~'
            )
    }) || chars.windows(2).any(|w| {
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

        let c0 = chars[i].to_ascii_lowercase();
        match c0 {
            '-' => {
                out.push('ー');
                i += 1;
                continue;
            }
            '.' => {
                out.push('。');
                i += 1;
                continue;
            }
            ',' => {
                out.push('、');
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
        ('で', 'ぃ') => Some("dhi"),
        ('ふ', 'ぁ') => Some("fa"),
        ('ふ', 'ぃ') => Some("fi"),
        ('ふ', 'ぇ') => Some("fe"),
        ('ふ', 'ぉ') => Some("fo"),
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
        ('t', 'w', 'u') => Some("とぅ"),
        ('d', 'w', 'u') => Some("どぅ"),
        ('k', 'w', 'a') => Some("くぁ"),
        ('g', 'w', 'a') => Some("ぐぁ"),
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
        ('f', 'y', 'u') => Some("ふゅ"),
        ('f', 'y', 'o') => Some("ふょ"),
        ('v', 'y', 'a') => Some("ゔゃ"),
        ('v', 'y', 'u') => Some("ゔゅ"),
        ('v', 'y', 'o') => Some("ゔょ"),
        ('w', 'h', 'a') => Some("うぁ"),
        ('w', 'h', 'i') => Some("うぃ"),
        ('w', 'h', 'e') => Some("うぇ"),
        ('w', 'h', 'o') => Some("うぉ"),
        ('x', 't', 'u') | ('l', 't', 'u') => Some("っ"),
        ('x', 'y', 'a') | ('l', 'y', 'a') => Some("ゃ"),
        ('x', 'y', 'u') | ('l', 'y', 'u') => Some("ゅ"),
        ('x', 'y', 'o') | ('l', 'y', 'o') => Some("ょ"),
        ('x', 'w', 'a') | ('l', 'w', 'a') => Some("ゎ"),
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
}
