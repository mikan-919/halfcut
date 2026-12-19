#![forbid(unsafe_code)]

//! Longest-prefix matching reading trie with built-in common Japanese vocabulary
//! plus MeCab/IPADIC CSV and 2-column TSV dictionary loaders.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use crate::romaji::to_hiragana;

#[derive(Debug, Default)]
struct TrieNode {
    /// Stored reading normalized to Hiragana.
    reading: Option<String>,
    children: HashMap<char, TrieNode>,
}

/// Character-indexed trie for longest-prefix lookup of Kanji / mixed-script surfaces.
#[derive(Debug, Default)]
pub struct ReadingTrie {
    root: TrieNode,
    entry_count: usize,
}

impl ReadingTrie {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a trie pre-populated with the built-in common Japanese word & morpheme table.
    pub fn with_builtin() -> Self {
        let mut trie = Self::new();
        for &(surface, reading) in BUILTIN_ENTRIES {
            trie.insert(surface, reading);
        }
        trie
    }

    pub fn len(&self) -> usize {
        self.entry_count
    }

    pub fn is_empty(&self) -> bool {
        self.entry_count == 0
    }

    /// Inserts a `(surface, reading)` pair. Reading is normalized to Hiragana.
    /// Returns `true` if this was a newly added surface.
    pub fn insert(&mut self, surface: &str, reading: &str) -> bool {
        let surface = surface.trim();
        let reading = reading.trim();
        if surface.is_empty() || reading.is_empty() || reading == "*" {
            return false;
        }
        let hira = to_hiragana(reading);
        let mut node = &mut self.root;
        for c in surface.chars() {
            node = node.children.entry(c).or_default();
        }
        let is_new = node.reading.is_none();
        node.reading = Some(hira);
        if is_new {
            self.entry_count += 1;
        }
        is_new
    }

    /// Returns the longest prefix match starting at `chars[start]`.
    /// Returns `(matched_char_len, reading_hiragana)`.
    pub fn longest_match(&self, chars: &[char], start: usize) -> Option<(usize, &str)> {
        let mut node = &self.root;
        let mut best: Option<(usize, &str)> = None;
        let mut offset = 0;

        while let Some(&c) = chars.get(start + offset) {
            match node.children.get(&c) {
                Some(next) => {
                    offset += 1;
                    node = next;
                    if let Some(ref r) = node.reading {
                        best = Some((offset, r.as_str()));
                    }
                }
                None => break,
            }
        }
        best
    }

    /// Loads an external dictionary file. Auto-detects format by extension or content:
    /// - `.tsv` or tab-delimited lines: `surface\treading` (2+ columns)
    /// - `.csv` or comma-delimited MeCab/IPADIC: surface in col 0, katakana reading in col 11
    ///
    /// Returns the number of entries loaded (inserted or updated).
    pub fn load_file<P: AsRef<Path>>(&mut self, path: P) -> io::Result<usize> {
        let path_ref = path.as_ref();
        let ext_is_tsv = path_ref
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("tsv"));

        let file = File::open(path_ref)?;
        let reader = BufReader::new(file);
        let mut loaded = 0usize;

        for line_res in reader.lines() {
            let line = line_res?;
            let line = line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }

            if ext_is_tsv || line.contains('\t') {
                let mut parts = line.split('\t');
                let surface = parts.next().unwrap_or("").trim();
                let reading = parts.next().unwrap_or("").trim();
                if !surface.is_empty() && !reading.is_empty() && reading != "*" {
                    self.insert(surface, reading);
                    loaded += 1;
                }
            } else {
                let cols = parse_csv_line(line);
                if cols.len() >= 12 {
                    let surface = cols[0].trim();
                    let reading = cols[11].trim();
                    if !surface.is_empty() && !reading.is_empty() && reading != "*" {
                        self.insert(surface, reading);
                        loaded += 1;
                    }
                }
            }
        }

        Ok(loaded)
    }
}

/// Minimal RFC-4180 compliant single-line CSV parser supporting double-quoted fields.
fn parse_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::with_capacity(14);
    let mut field = String::new();
    let mut chars = line.chars().peekable();
    let mut in_quotes = false;

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                ',' => {
                    fields.push(std::mem::take(&mut field));
                }
                '"' if field.is_empty() => {
                    in_quotes = true;
                }
                _ => field.push(c),
            }
        }
    }
    fields.push(field);
    fields
}

/// Built-in core Japanese vocabulary (single common words & morphemes, no sentences).
/// This allows `halfcut-datagen` to work out-of-the-box without requiring an external
/// IPADIC download while still supporting full external MeCab/IPADIC CSVs via `--dict`.
const BUILTIN_ENTRIES: &[(&str, &str)] = &[
    // Language, tech & verification terms
    ("日本語", "にほんご"),
    ("日本", "にほん"),
    ("英語", "えいご"),
    ("検証", "けんしょう"),
    ("開発", "かいはつ"),
    ("設計", "せっけい"),
    ("実装", "じっそう"),
    ("入力", "にゅうりょく"),
    ("出力", "しゅつりょく"),
    ("変換", "へんかん"),
    ("予測", "よそく"),
    ("学習", "がくしゅう"),
    ("評価", "ひょうか"),
    ("解析", "かいせき"),
    ("処理", "しょり"),
    ("実行", "じっこう"),
    ("確認", "かくにん"),
    ("設定", "せってい"),
    ("保存", "ほぞん"),
    ("削除", "さくじょ"),
    ("追加", "ついか"),
    ("更新", "こうしん"),
    ("検索", "けんさく"),
    ("比較", "ひかく"),
    ("速度", "そくど"),
    ("高速", "こうそく"),
    ("軽量", "けいりょう"),
    ("精度", "せいど"),
    ("性能", "せいのう"),
    ("構成", "こうせい"),
    ("管理", "かんり"),
    ("情報", "じょうほう"),
    ("データ", "でーた"),
    ("文章", "ぶんしょう"),
    ("単語", "たんご"),
    ("文字", "もじ"),
    ("漢字", "かんじ"),
    ("仮名", "かな"),
    ("平仮名", "ひらがな"),
    ("片仮名", "かたかな"),
    ("辞書", "じしょ"),
    ("記録", "きろく"),
    ("結果", "けっか"),
    ("問題", "もんだい"),
    ("課題", "かだい"),
    ("方法", "ほうほう"),
    ("機能", "きのう"),
    ("状態", "じょうたい"),
    ("環境", "かんきょう"),
    ("時間", "じかん"),
    ("変更", "へんこう"),
    ("開始", "かいし"),
    ("終了", "しゅうりょう"),
    ("使用", "しよう"),
    ("利用", "りよう"),
    ("作成", "さくせい"),
    ("生成", "せいせい"),
    ("表示", "ひょうじ"),
    ("選択", "せんたく"),
    ("確定", "かくてい"),
    ("修正", "しゅうせい"),
    ("調整", "ちょうせい"),
    ("対応", "たいおう"),
    ("必要", "ひつよう"),
    ("可能", "かのう"),
    ("重要", "じゅうよう"),
    ("簡単", "かんたん"),
    ("自然", "しぜん"),
    ("正確", "せいかく"),
    ("安全", "あんぜん"),
    ("基本", "きほん"),
    ("詳細", "しょうさい"),
    ("内容", "ないよう"),
    ("意味", "いみ"),
    ("目的", "もくてき"),
    ("理由", "りゆう"),
    ("例", "れい"),
    ("場合", "ばあい"),
    ("以上", "いじょう"),
    ("以下", "いか"),
    ("以前", "いぜん"),
    ("以後", "いご"),
    // Time & dates
    ("今日", "きょう"),
    ("明日", "あした"),
    ("昨日", "きのう"),
    ("今年", "ことし"),
    ("来年", "らいねん"),
    ("去年", "きょねん"),
    ("今月", "こんげつ"),
    ("来月", "らいげつ"),
    ("先月", "せんげつ"),
    ("今週", "こんしゅう"),
    ("毎日", "まいにち"),
    ("午前", "ごぜん"),
    ("午後", "ごご"),
    ("現在", "げんざい"),
    ("最近", "さいきん"),
    ("最初", "さいしょ"),
    ("最後", "さいご"),
    // Places & people
    ("東京", "とうきょう"),
    ("大阪", "おおさか"),
    ("京都", "きょうと"),
    ("横浜", "よこはま"),
    ("世界", "せかい"),
    ("社会", "しゃかい"),
    ("人間", "にんげん"),
    ("会社", "かいしゃ"),
    ("学校", "がっこう"),
    ("先生", "せんせい"),
    ("学生", "がくせい"),
    ("友達", "ともだち"),
    ("家族", "かぞく"),
    ("自分", "じぶん"),
    ("私", "わたし"),
    ("僕", "ぼく"),
    // Common nouns
    ("天気", "てんき"),
    ("電車", "でんしゃ"),
    ("時間", "じかん"),
    ("電話", "でんわ"),
    ("仕事", "しごと"),
    ("生活", "せいかつ"),
    ("経済", "けいざい"),
    ("文化", "ぶんか"),
    ("歴史", "れきし"),
    ("科学", "かがく"),
    ("技術", "ぎじゅつ"),
    ("研究", "けんきゅう"),
    ("大学", "だいがく"),
    ("問題", "もんだい"),
    ("質問", "しつもん"),
    ("回答", "かいとう"),
    ("説明", "せつめい"),
    ("紹介", "しょうかい"),
    ("連絡", "れんらく"),
    ("予約", "よやく"),
    ("注文", "ちゅうもん"),
    ("写真", "しゃしん"),
    ("動画", "どうが"),
    ("音楽", "おんがく"),
    ("映画", "えいが"),
    ("旅行", "りょこう"),
    ("料理", "りょうり"),
    ("食事", "しょくじ"),
    ("運動", "うんどう"),
    ("健康", "けんこう"),
    ("名前", "なまえ"),
    ("住所", "じゅうしょ"),
    ("場所", "ばしょ"),
    ("方向", "ほうこう"),
    ("意味", "いみ"),
    ("話", "はなし"),
    ("声", "こえ"),
    ("音", "おと"),
    ("心", "こころ"),
    ("体", "からだ"),
    ("手", "て"),
    ("目", "め"),
    ("口", "くち"),
    ("水", "みず"),
    ("火", "ひ"),
    ("風", "かぜ"),
    ("空", "そら"),
    ("雨", "あめ"),
    ("雪", "ゆき"),
    ("山", "やま"),
    ("川", "かわ"),
    ("海", "うみ"),
    ("花", "はな"),
    ("木", "き"),
    ("本", "ほん"),
    ("紙", "かみ"),
    ("車", "くるま"),
    ("家", "いえ"),
    ("部屋", "へや"),
    ("店", "みせ"),
    ("駅", "えき"),
    ("朝", "あさ"),
    ("昼", "ひる"),
    ("夜", "よる"),
    ("春", "はる"),
    ("夏", "なつ"),
    ("秋", "あき"),
    ("冬", "ふゆ"),
    ("年", "ねん"),
    ("月", "つき"),
    ("日", "ひ"),
    ("時", "じ"),
    ("分", "ふん"),
    ("秒", "びょう"),
    ("人", "ひと"),
    ("者", "もの"),
    ("物", "もの"),
    ("事", "こと"),
    ("所", "ところ"),
    ("中", "なか"),
    ("上", "うえ"),
    ("下", "した"),
    ("前", "まえ"),
    ("後", "あと"),
    ("左", "ひだり"),
    ("右", "みぎ"),
    ("外", "そと"),
    ("内", "うち"),
    ("間", "あいだ"),
    ("方", "ほう"),
    ("今", "いま"),
    ("新", "しん"),
    ("古", "ふる"),
    ("高", "たか"),
    ("低", "ひく"),
    ("長", "なが"),
    ("短", "みじか"),
    ("大", "おお"),
    ("小", "ちい"),
    ("多", "おお"),
    ("少", "すく"),
    ("良", "よ"),
    ("悪", "わる"),
    ("早", "はや"),
    ("遅", "おそ"),
    // Numbers
    ("一", "いち"),
    ("二", "に"),
    ("三", "さん"),
    ("四", "よん"),
    ("五", "ご"),
    ("六", "ろく"),
    ("七", "なな"),
    ("八", "はち"),
    ("九", "きゅう"),
    ("十", "じゅう"),
    ("百", "ひゃく"),
    ("千", "せん"),
    ("万", "まん"),
    ("億", "おく"),
    // Common verbs & adjectives (stem / dictionary forms)
    ("行く", "いく"),
    ("来る", "くる"),
    ("見る", "みる"),
    ("聞く", "きく"),
    ("言う", "いう"),
    ("話す", "はなす"),
    ("読む", "よむ"),
    ("書く", "かく"),
    ("食べる", "たべる"),
    ("飲む", "のむ"),
    ("買う", "かう"),
    ("売る", "うる"),
    ("作る", "つくる"),
    ("使う", "つかう"),
    ("知る", "しる"),
    ("思う", "おもう"),
    ("考える", "かんがえる"),
    ("分かる", "わかる"),
    ("学ぶ", "まなぶ"),
    ("教える", "おしえる"),
    ("働く", "はたらく"),
    ("休む", "やすむ"),
    ("遊ぶ", "あそぶ"),
    ("歩く", "あるく"),
    ("走る", "はしる"),
    ("寝る", "ねる"),
    ("起きる", "おきる"),
    ("開く", "ひらく"),
    ("閉じる", "とじる"),
    ("始める", "はじめる"),
    ("終わる", "おわる"),
    ("続ける", "つづける"),
    ("止める", "とめる"),
    ("変える", "かえる"),
    ("変わる", "かわる"),
    ("入る", "はいる"),
    ("出る", "でる"),
    ("持つ", "もつ"),
    ("取る", "とる"),
    ("置く", "おく"),
    ("送る", "おくる"),
    ("届く", "とどく"),
    ("使う", "つかう"),
    ("動く", "うごく"),
    ("作る", "つくる"),
    ("見つける", "みつける"),
    ("新しい", "あたらしい"),
    ("古い", "ふるい"),
    ("大きい", "おおきい"),
    ("小さい", "ちいさい"),
    ("高い", "たかい"),
    ("低い", "ひくい"),
    ("長い", "ながい"),
    ("短い", "みじかい"),
    ("多い", "おおい"),
    ("少ない", "すくない"),
    ("良い", "よい"),
    ("悪い", "わるい"),
    ("早い", "はやい"),
    ("速い", "はやい"),
    ("遅い", "おそい"),
    ("強い", "つよい"),
    ("弱い", "よわい"),
    ("難しい", "むずかしい"),
    ("易しい", "やさしい"),
    ("楽しい", "たのしい"),
    ("嬉しい", "うれしい"),
    ("美しい", "うつくしい"),
    ("正しい", "ただしい"),
    ("近い", "ちかい"),
    ("遠い", "とおい"),
    // Common single-kanji function/suffix entries
    ("語", "ご"),
    ("化", "か"),
    ("的", "てき"),
    ("性", "せい"),
    ("用", "よう"),
    ("版", "ばん"),
    ("系", "けい"),
    ("値", "ち"),
    ("数", "すう"),
    ("量", "りょう"),
    ("度", "ど"),
    ("率", "りつ"),
    ("回", "かい"),
    ("件", "けん"),
    ("点", "てん"),
    ("個", "こ"),
    ("名", "めい"),
    ("部", "ぶ"),
    ("章", "しょう"),
    ("節", "せつ"),
    ("行", "ぎょう"),
    ("列", "れつ"),
    ("型", "がた"),
    ("法", "ほう"),
    ("式", "しき"),
    ("機", "き"),
    ("器", "き"),
    ("表", "ひょう"),
    ("図", "ず"),
    ("線", "せん"),
    ("面", "めん"),
    ("層", "そう"),
    ("群", "ぐん"),
    ("網", "もう"),
];
