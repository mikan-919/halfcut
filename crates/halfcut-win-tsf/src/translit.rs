//! Zero-dependency Romaji / Kana / Katakana / Alphanumeric transliteration helpers and
//! forced-mode badges shared by `Win32CandidateWindow`, `Win32TeachWindow`, and `TsfTipController`.

use halfcut_ipc::WireKey;

/// Active forced-conversion mode displayed in the Candidate Card / Mode Pill HUD.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ForcedModeBadge {
    #[default]
    Auto,
    Hiragana,
    Katakana,
    HalfKatakana,
    FullAscii,
    HalfAscii,
}

impl ForcedModeBadge {
    pub const ALL_PILLS: [Self; 6] = [
        Self::Auto,
        Self::Hiragana,
        Self::Katakana,
        Self::HalfKatakana,
        Self::FullAscii,
        Self::HalfAscii,
    ];

    pub const fn pill_label(self, is_active: bool) -> &'static str {
        match (self, is_active) {
            (Self::Auto, true) => "✦ 漢字",
            (Self::Auto, false) => "漢字",
            (Self::Hiragana, true) => "✦ かな",
            (Self::Hiragana, false) => "かな",
            (Self::Katakana, true) => "✦ カナ",
            (Self::Katakana, false) => "カナ",
            (Self::HalfKatakana, true) => "✦ 半ｶﾅ",
            (Self::HalfKatakana, false) => "半ｶﾅ",
            (Self::FullAscii, true) => "✦ 全英",
            (Self::FullAscii, false) => "全英",
            (Self::HalfAscii, true) => "✦ 半英",
            (Self::HalfAscii, false) => "半英",
        }
    }

    pub const fn to_wire_key(self) -> WireKey {
        match self {
            Self::Auto => WireKey::ForceJapanese,
            Self::Hiragana => WireKey::F6,
            Self::Katakana => WireKey::F7,
            Self::HalfKatakana => WireKey::F8,
            Self::FullAscii => WireKey::F9,
            Self::HalfAscii => WireKey::F10,
        }
    }
}

/// Quick-fill forced conversion pill modes inside the `Ctrl`×2 correction card (`Win32TeachWindow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TeachQuickMode {
    Hiragana,
    Katakana,
    HalfKatakana,
    FullAscii,
    HalfAscii,
}

impl TeachQuickMode {
    pub const ALL: [Self; 5] = [
        Self::Hiragana,
        Self::Katakana,
        Self::HalfKatakana,
        Self::FullAscii,
        Self::HalfAscii,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hiragana => "F6 かな",
            Self::Katakana => "F7 カナ",
            Self::HalfKatakana => "F8 半ｶﾅ",
            Self::FullAscii => "F9 全英",
            Self::HalfAscii => "F10 半英",
        }
    }
}

/// Converts `raw` Romaji into forced Hiragana (normalizing uppercase ASCII and resolving trailing `'n'`).
pub fn translit_hiragana(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut out = String::with_capacity(lower.len() * 3);
    let mut i = 0;

    while i < chars.len() {
        let c0 = chars[i];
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

        let at = |offset: usize| -> Option<char> { chars.get(i + offset).copied() };

        if c0 == 'n' {
            if let Some(c1) = at(1) {
                if c1 == '\'' || c1 == 'n' {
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
                out.push('ん');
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
            && matches!((c0, c1, c2, c3), ('x' | 'l', 't', 's', 'u'))
        {
            out.push('っ');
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

/// Converts `raw` Romaji into Full-width Katakana (`F7`).
pub fn translit_katakana(raw: &str) -> String {
    hiragana_to_katakana(&translit_hiragana(raw))
}

/// Converts `raw` Romaji into Half-width Katakana (`F8`).
pub fn translit_half_katakana(raw: &str) -> String {
    let full_kata = translit_katakana(raw);
    let mut out = String::with_capacity(full_kata.len());
    for ch in full_kata.chars() {
        let mapped = match ch {
            'ア' => "ｱ",
            'イ' => "ｲ",
            'ウ' => "ｳ",
            'エ' => "ｴ",
            'オ' => "ｵ",
            'カ' => "ｶ",
            'キ' => "ｷ",
            'ク' => "ｸ",
            'ケ' => "ｹ",
            'コ' => "ｺ",
            'サ' => "ｻ",
            'シ' => "ｼ",
            'ス' => "ｽ",
            'セ' => "ｾ",
            'ソ' => "ｿ",
            'タ' => "ﾀ",
            'チ' => "ﾁ",
            'ツ' => "ﾂ",
            'テ' => "ﾃ",
            'ト' => "ﾄ",
            'ナ' => "ﾅ",
            'ニ' => "ﾆ",
            'ヌ' => "ﾇ",
            'ネ' => "ﾈ",
            'ノ' => "ﾉ",
            'ハ' => "ﾊ",
            'ヒ' => "ﾋ",
            'フ' => "ﾌ",
            'ヘ' => "ﾍ",
            'ホ' => "ﾎ",
            'マ' => "ﾏ",
            'ミ' => "ﾐ",
            'ム' => "ﾑ",
            'メ' => "ﾒ",
            'モ' => "ﾓ",
            'ヤ' => "ﾔ",
            'ユ' => "ﾕ",
            'ヨ' => "ﾖ",
            'ラ' => "ﾗ",
            'リ' => "ﾘ",
            'ル' => "ﾙ",
            'レ' => "ﾚ",
            'ロ' => "ﾛ",
            'ワ' => "ﾜ",
            'ヲ' => "ｦ",
            'ン' => "ﾝ",
            'ァ' => "ｧ",
            'ィ' => "ｨ",
            'ゥ' => "ｩ",
            'ェ' => "ｪ",
            'ォ' => "ｫ",
            'ャ' => "ｬ",
            'ュ' => "ｭ",
            'ョ' => "ｮ",
            'ッ' => "ｯ",
            'ガ' => "ｶﾞ",
            'ギ' => "ｷﾞ",
            'グ' => "ｸﾞ",
            'ゲ' => "ｹﾞ",
            'ゴ' => "ｺﾞ",
            'ザ' => "ｻﾞ",
            'ジ' => "ｼﾞ",
            'ズ' => "ｽﾞ",
            'ゼ' => "ｾﾞ",
            'ゾ' => "ｿﾞ",
            'ダ' => "ﾀﾞ",
            'ヂ' => "ﾁﾞ",
            'ヅ' => "ﾂﾞ",
            'デ' => "ﾃﾞ",
            'ド' => "ﾄﾞ",
            'バ' => "ﾊﾞ",
            'ビ' => "ﾋﾞ",
            'ブ' => "ﾌﾞ",
            'ベ' => "ﾍﾞ",
            'ボ' => "ﾎﾞ",
            'パ' => "ﾊﾟ",
            'ピ' => "ﾋﾟ",
            'プ' => "ﾌﾟ",
            'ペ' => "ﾍﾟ",
            'ポ' => "ﾎﾟ",
            'ヴ' => "ｳﾞ",
            'ー' => "ｰ",
            '。' => "｡",
            '、' => "､",
            '「' => "｢",
            '」' => "｣",
            '・' => "･",
            _ => "",
        };
        if !mapped.is_empty() {
            out.push_str(mapped);
        } else {
            out.push(ch);
        }
    }
    out
}

/// Converts `raw` ASCII with case cycle `step` (`0 = as-typed`, `1 = UPPER`, `2 = Title`, `3 = lower`).
pub fn translit_half_ascii(raw: &str, step: u8) -> String {
    let all_lower = raw
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .all(|c| c.is_ascii_lowercase());
    if all_lower {
        match step % 3 {
            0 => raw.to_string(),
            1 => raw.to_ascii_uppercase(),
            _ => to_ascii_title_case(raw),
        }
    } else {
        match step % 4 {
            0 => raw.to_string(),
            1 => raw.to_ascii_lowercase(),
            2 => raw.to_ascii_uppercase(),
            _ => to_ascii_title_case(raw),
        }
    }
}

/// Converts `raw` ASCII into Full-width Alphanumeric (`F9`) with case cycle `step`.
pub fn translit_full_ascii(raw: &str, step: u8) -> String {
    let cased = translit_half_ascii(raw, step);
    cased
        .chars()
        .map(|ch| {
            if ch == ' ' {
                '\u{3000}'
            } else if ('!'..='~').contains(&ch) {
                char::from_u32((ch as u32) - 0x21 + 0xFF01).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

/// Identifies whether `current_text` matches one of the 5 quick conversion forms for `raw`.
pub fn detect_matching_quick_mode(raw: &str, current_text: &str) -> Option<TeachQuickMode> {
    if raw.is_empty() || current_text.is_empty() {
        return None;
    }
    if current_text == translit_hiragana(raw) {
        return Some(TeachQuickMode::Hiragana);
    }
    if current_text == translit_katakana(raw) {
        return Some(TeachQuickMode::Katakana);
    }
    if current_text == translit_half_katakana(raw) {
        return Some(TeachQuickMode::HalfKatakana);
    }
    for s in 0..4u8 {
        if current_text == translit_full_ascii(raw, s) {
            return Some(TeachQuickMode::FullAscii);
        }
    }
    if current_text.eq_ignore_ascii_case(raw) {
        return Some(TeachQuickMode::HalfAscii);
    }
    None
}

fn hiragana_to_katakana(input: &str) -> String {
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

fn to_ascii_title_case(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut at_word_head = true;
    for ch in raw.chars() {
        if ch.is_ascii_alphabetic() {
            if at_word_head {
                out.push(ch.to_ascii_uppercase());
                at_word_head = false;
            } else {
                out.push(ch.to_ascii_lowercase());
            }
        } else {
            out.push(ch);
            at_word_head = matches!(ch, ' ' | '_' | '-' | '/' | '.');
        }
    }
    out
}

#[inline]
const fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o')
}

#[inline]
const fn is_vowel_or_y(c: char) -> bool {
    matches!(c, 'a' | 'i' | 'u' | 'e' | 'o' | 'y')
}

fn match_z_symbol(a: char, b: char) -> Option<&'static str> {
    if a != 'z' {
        return None;
    }
    match b {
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
        ('n', 'o') => Some("の"),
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
        _ => None,
    }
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
    fn translit_covers_hiragana_katakana_half_katakana_and_ascii_cycles() {
        assert_eq!(translit_hiragana("nihon"), "にほん");
        assert_eq!(translit_hiragana("NIHONGO"), "にほんご");
        assert_eq!(translit_katakana("garoa"), "ガロア");
        assert_eq!(translit_half_katakana("garoa"), "ｶﾞﾛｱ");
        assert_eq!(translit_full_ascii("garoa", 0), "ｇａｒｏａ");
        assert_eq!(translit_full_ascii("garoa", 1), "ＧＡＲＯＡ");
        assert_eq!(translit_full_ascii("garoa", 2), "Ｇａｒｏａ");
        assert_eq!(translit_half_ascii("garoa", 0), "garoa");
        assert_eq!(translit_half_ascii("garoa", 1), "GAROA");
        assert_eq!(translit_half_ascii("garoa", 2), "Garoa");

        assert_eq!(
            detect_matching_quick_mode("garoa", "がろあ"),
            Some(TeachQuickMode::Hiragana)
        );
        assert_eq!(
            detect_matching_quick_mode("garoa", "ガロア"),
            Some(TeachQuickMode::Katakana)
        );
        assert_eq!(
            detect_matching_quick_mode("garoa", "ｶﾞﾛｱ"),
            Some(TeachQuickMode::HalfKatakana)
        );
        assert_eq!(
            detect_matching_quick_mode("garoa", "Garoa"),
            Some(TeachQuickMode::HalfAscii)
        );
    }
}
