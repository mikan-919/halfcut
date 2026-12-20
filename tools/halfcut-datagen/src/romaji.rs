#![forbid(unsafe_code)]

//! Kana (Hiragana & Katakana) to Romaji conversion supporting Hepburn and Kunrei/Nihon-shiki.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RomajiScheme {
    Hepburn,
    Kunrei,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RomajiOptions {
    pub scheme: RomajiScheme,
    /// Use `nn` instead of `n` before consonants (in addition to vowels/`y`).
    pub double_n: bool,
    /// Use explicit `xtu` / `ltu` instead of doubling the next consonant for sokuon (`っ`/`ッ`).
    pub sokuon_explicit: Option<&'static str>,
    /// Use `wo` (false) or `o` (true) for `を`/`ヲ`.
    pub wo_as_o: bool,
    /// Use single `n` (Hepburn `konnichi`, `annai`) instead of `nn` (`konnnichi`) for `ん` before `な`-row (`n*`).
    pub single_n_before_n: bool,
    /// Romanize word/clause-final `は`/`ハ` (after >= 1 preceding kana) as phonetic `wa` (e.g., `こんにちは` -> `konnichiwa`, `私は` -> `watashiwa`).
    pub trailing_ha_as_wa: bool,
}

impl Default for RomajiOptions {
    fn default() -> Self {
        Self {
            scheme: RomajiScheme::Hepburn,
            double_n: false,
            sokuon_explicit: None,
            wo_as_o: false,
            single_n_before_n: false,
            trailing_ha_as_wa: false,
        }
    }
}

/// Normalizes a Katakana character to its Hiragana equivalent when applicable.
#[inline]
pub fn katakana_to_hiragana_char(c: char) -> char {
    let code = c as u32;
    if (0x30A1..=0x30F6).contains(&code) {
        char::from_u32(code - 0x60).unwrap_or(c)
    } else {
        c
    }
}

/// Normalizes a string by converting Katakana (`ァ..ヶ`) to Hiragana (`ぁ..ゖ`).
pub fn to_hiragana(s: &str) -> String {
    s.chars().map(katakana_to_hiragana_char).collect()
}

/// Returns true if `c` is a Hiragana or Katakana character (including `ー` and `ヴ`).
#[inline]
pub fn is_kana(c: char) -> bool {
    let code = c as u32;
    (0x3041..=0x3096).contains(&code)
        || (0x3099..=0x309F).contains(&code)
        || (0x30A1..=0x30FA).contains(&code)
        || (0x30FC..=0x30FF).contains(&code)
}

/// Returns true if `c` is a CJK Unified Ideograph or iteration mark (`々`).
#[inline]
pub fn is_kanji(c: char) -> bool {
    let code = c as u32;
    c == '々'
        || c == '〆'
        || c == '〇'
        || (0x3400..=0x4DBF).contains(&code)
        || (0x4E00..=0x9FFF).contains(&code)
        || (0xF900..=0xFAFF).contains(&code)
}

/// Converts a single Hiragana digraph (2 chars) into romaji if recognized.
fn digraph_romaji(a: char, b: char, scheme: RomajiScheme) -> Option<&'static str> {
    let hep = matches!(scheme, RomajiScheme::Hepburn);
    match (a, b) {
        // きゃ / きゅ / きょ
        ('き', 'ゃ') => Some("kya"),
        ('き', 'ゅ') => Some("kyu"),
        ('き', 'ょ') => Some("kyo"),
        ('き', 'ぇ') => Some("kye"),
        // ぎゃ / ぎゅ / ぎょ
        ('ぎ', 'ゃ') => Some("gya"),
        ('ぎ', 'ゅ') => Some("gyu"),
        ('ぎ', 'ょ') => Some("gyo"),
        ('ぎ', 'ぇ') => Some("gye"),
        // しゃ / しゅ / しょ / しぇ
        ('し', 'ゃ') => Some(if hep { "sha" } else { "sya" }),
        ('し', 'ゅ') => Some(if hep { "shu" } else { "syu" }),
        ('し', 'ょ') => Some(if hep { "sho" } else { "syo" }),
        ('し', 'ぇ') => Some(if hep { "she" } else { "sye" }),
        // じゃ / じゅ / じょ / じぇ
        ('じ', 'ゃ') => Some(if hep { "ja" } else { "zya" }),
        ('じ', 'ゅ') => Some(if hep { "ju" } else { "zyu" }),
        ('じ', 'ょ') => Some(if hep { "jo" } else { "zyo" }),
        ('じ', 'ぇ') => Some(if hep { "je" } else { "zye" }),
        // ちゃ / ちゅ / ちょ / ちぇ
        ('ち', 'ゃ') => Some(if hep { "cha" } else { "tya" }),
        ('ち', 'ゅ') => Some(if hep { "chu" } else { "tyu" }),
        ('ち', 'ょ') => Some(if hep { "cho" } else { "tyo" }),
        ('ち', 'ぇ') => Some(if hep { "che" } else { "tye" }),
        // ぢゃ / ぢゅ / ぢょ
        ('ぢ', 'ゃ') => Some(if hep { "dya" } else { "dya" }),
        ('ぢ', 'ゅ') => Some(if hep { "dyu" } else { "dyu" }),
        ('ぢ', 'ょ') => Some(if hep { "dyo" } else { "dyo" }),
        // にゃ / にゅ / にょ
        ('に', 'ゃ') => Some("nya"),
        ('に', 'ゅ') => Some("nyu"),
        ('に', 'ょ') => Some("nyo"),
        ('に', 'ぇ') => Some("nye"),
        // ひゃ / ひゅ / ひょ
        ('ひ', 'ゃ') => Some("hya"),
        ('ひ', 'ゅ') => Some("hyu"),
        ('ひ', 'ょ') => Some("hyo"),
        ('ひ', 'ぇ') => Some("hye"),
        // びゃ / びゅ / びょ
        ('び', 'ゃ') => Some("bya"),
        ('び', 'ゅ') => Some("byu"),
        ('び', 'ょ') => Some("byo"),
        ('び', 'ぇ') => Some("bye"),
        // ぴゃ / ぴゅ / ぴょ
        ('ぴ', 'ゃ') => Some("pya"),
        ('ぴ', 'ゅ') => Some("pyu"),
        ('ぴ', 'ょ') => Some("pyo"),
        ('ぴ', 'ぇ') => Some("pye"),
        // みゃ / みゅ / みょ
        ('み', 'ゃ') => Some("mya"),
        ('み', 'ゅ') => Some("myu"),
        ('み', 'ょ') => Some("myo"),
        ('み', 'ぇ') => Some("mye"),
        // りゃ / りゅ / りょ
        ('り', 'ゃ') => Some("rya"),
        ('り', 'ゅ') => Some("ryu"),
        ('り', 'ょ') => Some("ryo"),
        ('り', 'ぇ') => Some("rye"),
        // Extended foreign sounds (ファ/フィ/フェ/フォ/フュ)
        ('ふ', 'ぁ') => Some("fa"),
        ('ふ', 'ぃ') => Some("fi"),
        ('ふ', 'ぇ') => Some("fe"),
        ('ふ', 'ぉ') => Some("fo"),
        ('ふ', 'ゅ') => Some("fyu"),
        // ティ/ディ/トゥ/ドゥ/テュ/デュ
        ('て', 'ぃ') => Some("ti"),
        ('て', 'ゅ') => Some("tyu"),
        ('で', 'ぃ') => Some("di"),
        ('で', 'ゅ') => Some("dyu"),
        ('と', 'ぅ') => Some("tu"),
        ('ど', 'ぅ') => Some("du"),
        // ヴァ/ヴィ/ヴェ/ヴォ/ヴュ
        ('ゔ', 'ぁ') => Some("va"),
        ('ゔ', 'ぃ') => Some("vi"),
        ('ゔ', 'ぇ') => Some("ve"),
        ('ゔ', 'ぉ') => Some("vo"),
        ('ゔ', 'ゅ') => Some("vyu"),
        // ウィ/ウェ/ウォ
        ('う', 'ぃ') => Some("wi"),
        ('う', 'ぇ') => Some("we"),
        ('う', 'ぉ') => Some("wo"),
        // ツァ/ツィ/ツェ/ツォ
        ('つ', 'ぁ') => Some("tsa"),
        ('つ', 'ぃ') => Some("tsi"),
        ('つ', 'ぇ') => Some("tse"),
        ('つ', 'ぉ') => Some("tso"),
        // クァ/クィ/クェ/クォ
        ('く', 'ぁ') => Some("kwa"),
        ('く', 'ぃ') => Some("kwi"),
        ('く', 'ぇ') => Some("kwe"),
        ('く', 'ぉ') => Some("kwo"),
        _ => None,
    }
}

/// Converts a single Hiragana monograph into romaji if recognized.
fn monograph_romaji(c: char, opts: RomajiOptions) -> Option<&'static str> {
    let hep = matches!(opts.scheme, RomajiScheme::Hepburn);
    match c {
        'あ' => Some("a"),
        'い' => Some("i"),
        'う' => Some("u"),
        'え' => Some("e"),
        'お' => Some("o"),

        'か' => Some("ka"),
        'き' => Some("ki"),
        'く' => Some("ku"),
        'け' => Some("ke"),
        'こ' => Some("ko"),

        'さ' => Some("sa"),
        'し' => Some(if hep { "shi" } else { "si" }),
        'す' => Some("su"),
        'せ' => Some("se"),
        'そ' => Some("so"),

        'た' => Some("ta"),
        'ち' => Some(if hep { "chi" } else { "ti" }),
        'つ' => Some(if hep { "tsu" } else { "tu" }),
        'て' => Some("te"),
        'と' => Some("to"),

        'な' => Some("na"),
        'に' => Some("ni"),
        'ぬ' => Some("nu"),
        'ね' => Some("ne"),
        'の' => Some("no"),

        'は' => Some("ha"),
        'ひ' => Some("hi"),
        'ふ' => Some(if hep { "fu" } else { "hu" }),
        'へ' => Some("he"),
        'ほ' => Some("ho"),

        'ま' => Some("ma"),
        'み' => Some("mi"),
        'む' => Some("mu"),
        'め' => Some("me"),
        'も' => Some("mo"),

        'や' => Some("ya"),
        'ゆ' => Some("yu"),
        'よ' => Some("yo"),

        'ら' => Some("ra"),
        'り' => Some("ri"),
        'る' => Some("ru"),
        'れ' => Some("re"),
        'ろ' => Some("ro"),

        'わ' => Some("wa"),
        'ゐ' => Some("wi"),
        'ゑ' => Some("we"),
        'を' => Some(if opts.wo_as_o { "o" } else { "wo" }),

        'が' => Some("ga"),
        'ぎ' => Some("gi"),
        'ぐ' => Some("gu"),
        'げ' => Some("ge"),
        'ご' => Some("go"),

        'ざ' => Some("za"),
        'じ' => Some(if hep { "ji" } else { "zi" }),
        'ず' => Some("zu"),
        'ぜ' => Some("ze"),
        'ぞ' => Some("zo"),

        'だ' => Some("da"),
        'ぢ' => Some(if hep { "ji" } else { "di" }),
        'づ' => Some(if hep { "zu" } else { "du" }),
        'で' => Some("de"),
        'ど' => Some("do"),

        'ば' => Some("ba"),
        'び' => Some("bi"),
        'ぶ' => Some("bu"),
        'べ' => Some("be"),
        'ぼ' => Some("bo"),

        'ぱ' => Some("pa"),
        'ぴ' => Some("pi"),
        'ぷ' => Some("pu"),
        'ぺ' => Some("pe"),
        'ぽ' => Some("po"),

        'ゔ' => Some("vu"),

        // Small kana standalone fallback
        'ぁ' => Some("xa"),
        'ぃ' => Some("xi"),
        'ぅ' => Some("xu"),
        'ぇ' => Some("xe"),
        'ぉ' => Some("xo"),
        'ゃ' => Some("xya"),
        'ゅ' => Some("xyu"),
        'ょ' => Some("xyo"),
        'ゎ' => Some("xwa"),

        _ => None,
    }
}

#[inline]
fn is_vowel_byte(b: u8) -> bool {
    matches!(b, b'a' | b'i' | b'u' | b'e' | b'o')
}

/// Converts a Kana (Hiragana and/or Katakana) string into Romaji using the provided options.
///
/// Non-kana characters (such as ASCII punctuation or spaces) are preserved verbatim.
pub fn kana_to_romaji(input: &str, opts: RomajiOptions) -> String {
    let hira: Vec<char> = input.chars().map(katakana_to_hiragana_char).collect();
    let mut out = String::with_capacity(hira.len() * 2);
    let mut i = 0;

    while i < hira.len() {
        let c = hira[i];

        // Choonpu (ー): lengthen the previous vowel, or emit `-` if none.
        if c == 'ー' {
            if let Some(&last) = out.as_bytes().last() {
                if is_vowel_byte(last) {
                    out.push(last as char);
                    i += 1;
                    continue;
                }
            }
            out.push('-');
            i += 1;
            continue;
        }

        // Sokuon (っ / ッ)
        if c == 'っ' {
            if let Some(explicit) = opts.sokuon_explicit {
                out.push_str(explicit);
                i += 1;
                continue;
            }
            if i + 1 < hira.len() {
                let next_romaji = if i + 2 < hira.len() {
                    digraph_romaji(hira[i + 1], hira[i + 2], opts.scheme)
                        .or_else(|| monograph_romaji(hira[i + 1], opts))
                } else {
                    monograph_romaji(hira[i + 1], opts)
                };
                if let Some(nr) = next_romaji {
                    let first = nr.as_bytes()[0];
                    if first.is_ascii_alphabetic() && !is_vowel_byte(first) {
                        out.push(first as char);
                        i += 1;
                        continue;
                    }
                }
            }
            out.push_str("xtu");
            i += 1;
            continue;
        }

        // Syllabic nasal (ん / ン)
        if c == 'ん' {
            let needs_double = if opts.double_n {
                true
            } else if let Some(&next) = hira.get(i + 1) {
                let next_romaji = if i + 2 < hira.len() {
                    digraph_romaji(next, hira[i + 2], opts.scheme)
                        .or_else(|| monograph_romaji(next, opts))
                } else {
                    monograph_romaji(next, opts)
                };
                match next_romaji {
                    Some(nr) => {
                        let first = nr.as_bytes()[0];
                        is_vowel_byte(first)
                            || first == b'y'
                            || (first == b'n' && !opts.single_n_before_n)
                    }
                    None => next == 'ん' || next == 'ー',
                }
            } else {
                false
            };

            if needs_double {
                out.push_str("nn");
            } else {
                out.push('n');
            }
            i += 1;
            continue;
        }

        // Try digraph (2-char) first
        if i + 1 < hira.len() {
            if let Some(d) = digraph_romaji(c, hira[i + 1], opts.scheme) {
                out.push_str(d);
                i += 2;
                continue;
            }
        }

        // Try monograph (1-char)
        if opts.trailing_ha_as_wa && c == 'は' && i >= 1 && i + 1 == hira.len() {
            out.push_str("wa");
            i += 1;
            continue;
        }
        if let Some(m) = monograph_romaji(c, opts) {
            out.push_str(m);
            i += 1;
            continue;
        }

        // Pass through non-kana character
        out.push(c);
        i += 1;
    }

    out
}

/// Converts a Kana string into a list of per-mora romaji chunks so downstream
/// curriculum transforms can preserve mora-initial vowels cleanly.
pub fn kana_to_morae(input: &str, opts: RomajiOptions) -> Vec<String> {
    let hira: Vec<char> = input.chars().map(katakana_to_hiragana_char).collect();
    let mut morae = Vec::with_capacity(hira.len());
    let mut i = 0;

    while i < hira.len() {
        let c = hira[i];

        if c == 'ー' {
            if let Some(prev) = morae
                .last()
                .and_then(|s: &String| s.as_bytes().last().copied())
            {
                if is_vowel_byte(prev) {
                    morae.push((prev as char).to_string());
                    i += 1;
                    continue;
                }
            }
            morae.push("-".to_string());
            i += 1;
            continue;
        }

        if c == 'っ' {
            if let Some(explicit) = opts.sokuon_explicit {
                morae.push(explicit.to_string());
                i += 1;
                continue;
            }
            if i + 1 < hira.len() {
                let next_romaji = if i + 2 < hira.len() {
                    digraph_romaji(hira[i + 1], hira[i + 2], opts.scheme)
                        .or_else(|| monograph_romaji(hira[i + 1], opts))
                } else {
                    monograph_romaji(hira[i + 1], opts)
                };
                if let Some(nr) = next_romaji {
                    let first = nr.as_bytes()[0];
                    if first.is_ascii_alphabetic() && !is_vowel_byte(first) {
                        morae.push((first as char).to_string());
                        i += 1;
                        continue;
                    }
                }
            }
            morae.push("xtu".to_string());
            i += 1;
            continue;
        }

        if c == 'ん' {
            let needs_double = if opts.double_n {
                true
            } else if let Some(&next) = hira.get(i + 1) {
                let next_romaji = if i + 2 < hira.len() {
                    digraph_romaji(next, hira[i + 2], opts.scheme)
                        .or_else(|| monograph_romaji(next, opts))
                } else {
                    monograph_romaji(next, opts)
                };
                match next_romaji {
                    Some(nr) => {
                        let first = nr.as_bytes()[0];
                        is_vowel_byte(first)
                            || first == b'y'
                            || (first == b'n' && !opts.single_n_before_n)
                    }
                    None => next == 'ん' || next == 'ー',
                }
            } else {
                false
            };
            morae.push(if needs_double { "nn" } else { "n" }.to_string());
            i += 1;
            continue;
        }

        if i + 1 < hira.len() {
            if let Some(d) = digraph_romaji(c, hira[i + 1], opts.scheme) {
                morae.push(d.to_string());
                i += 2;
                continue;
            }
        }

        if opts.trailing_ha_as_wa && c == 'は' && i >= 1 && i + 1 == hira.len() {
            morae.push("wa".to_string());
            i += 1;
            continue;
        }
        if let Some(m) = monograph_romaji(c, opts) {
            morae.push(m.to_string());
            i += 1;
            continue;
        }

        morae.push(c.to_string());
        i += 1;
    }

    morae
}
