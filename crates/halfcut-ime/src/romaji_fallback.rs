//! Deterministic Kunrei/Hepburn romaji-to-hiragana and hiragana-to-katakana
//! fallback converter with zero external dependencies.

pub fn romaji_to_hiragana_best_effort(input: &str) -> String {
    let lower: Vec<char> = input.chars().map(|c| c.to_ascii_lowercase()).collect();
    if !lower
        .iter()
        .any(|&c| is_vowel(c) || matches!(c, '-' | '.' | ',' | '[' | ']' | '\''))
        && !lower.windows(2).any(|w| w[0] == 'n' && w[1] == 'n')
    {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() * 2);
    let mut i = 0;

    while i < lower.len() {
        let c0 = lower[i];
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
            _ => {}
        }

        if c0 == 'n' {
            if let Some(&c1) = lower.get(i + 1) {
                if c1 == '\'' {
                    out.push('ん');
                    i += 2;
                    continue;
                }
                if c1 == 'n' {
                    let after_nn = lower.get(i + 2).copied();
                    if matches!(after_nn, Some('a' | 'i' | 'u' | 'e' | 'o' | 'y')) {
                        out.push('ん');
                        i += 1;
                    } else {
                        out.push('ん');
                        i += 2;
                    }
                    continue;
                }
                if !is_vowel_or_y(c1) && c1.is_ascii_alphabetic() {
                    out.push('ん');
                    i += 1;
                    continue;
                }
            } else {
                out.push('n');
                i += 1;
                continue;
            }
        }

        if c0 == 't' && lower.get(i + 1) == Some(&'c') && lower.get(i + 2) == Some(&'h') {
            out.push('っ');
            i += 1;
            continue;
        }

        if c0.is_ascii_alphabetic()
            && !is_vowel(c0)
            && c0 != 'n'
            && lower.get(i + 1) == Some(&c0)
        {
            out.push('っ');
            i += 1;
            continue;
        }

        if i + 4 <= lower.len()
            && let Some(kana) = match_4(lower[i], lower[i + 1], lower[i + 2], lower[i + 3])
        {
            out.push_str(kana);
            i += 4;
            continue;
        }

        if i + 3 <= lower.len()
            && let Some(kana) = match_3(lower[i], lower[i + 1], lower[i + 2])
        {
            out.push_str(kana);
            i += 3;
            continue;
        }

        if i + 2 <= lower.len()
            && let Some(kana) = match_2(lower[i], lower[i + 1])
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
    match (a, b) {
        ('k', 'a') => Some("か"),
        ('k', 'i') => Some("き"),
        ('k', 'u') => Some("く"),
        ('k', 'e') => Some("け"),
        ('k', 'o') => Some("こ"),
        ('g', 'a') => Some("が"),
        ('g', 'i') => Some("ぎ"),
        ('g', 'u') => Some("ぐ"),
        ('g', 'e') => Some("げ"),
        ('g', 'o') => Some("ご"),
        ('s', 'a') => Some("さ"),
        ('s', 'i') => Some("し"),
        ('s', 'u') => Some("す"),
        ('s', 'e') => Some("せ"),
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
    fn converts_konnichiha_and_katakana() {
        let hira = romaji_to_hiragana_best_effort("konnichiha");
        assert_eq!(hira, "こんにちは");
        assert_eq!(hiragana_to_katakana(&hira), "コンニチハ");
    }

    #[test]
    fn converts_hepburn_and_kunrei_variants() {
        assert_eq!(romaji_to_hiragana_best_effort("shichi"), "しち");
        assert_eq!(romaji_to_hiragana_best_effort("siti"), "しち");
        assert_eq!(romaji_to_hiragana_best_effort("tsuki"), "つき");
        assert_eq!(romaji_to_hiragana_best_effort("tuki"), "つき");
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
    }
}
