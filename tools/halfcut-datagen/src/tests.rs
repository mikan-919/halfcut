use super::*;

#[test]
fn test_romaji_hepburn_and_kunrei() {
    let hep = RomajiOptions {
        scheme: RomajiScheme::Hepburn,
        ..RomajiOptions::default()
    };
    let kun = RomajiOptions {
        scheme: RomajiScheme::Kunrei,
        ..RomajiOptions::default()
    };

    assert_eq!(kana_to_romaji("こんにちは", hep), "konnnichiha");
    assert_eq!(kana_to_romaji("しんよう", hep), "shinnyou");
    assert_eq!(kana_to_romaji("しんよう", kun), "sinnyou");
    assert_eq!(kana_to_romaji("しんぶん", hep), "shinbun");
    assert_eq!(kana_to_romaji("しゃちゅちょ", hep), "shachucho");
    assert_eq!(kana_to_romaji("しゃちゅちょ", kun), "syatyutyo");
    assert_eq!(kana_to_romaji("ふじさん", hep), "fujisan");
    assert_eq!(kana_to_romaji("ふじさん", kun), "huzisan");

    let phonetic_hep = RomajiOptions {
        scheme: RomajiScheme::Hepburn,
        single_n_before_n: true,
        trailing_ha_as_wa: true,
        ..RomajiOptions::default()
    };
    assert_eq!(kana_to_romaji("こんにちは", phonetic_hep), "konnichiwa");
    assert_eq!(kana_to_romaji("あんない", phonetic_hep), "annai");
    assert_eq!(kana_to_romaji("は", phonetic_hep), "ha");
}

#[test]
fn test_romaji_sokuon_extended_and_choonpu() {
    let hep = RomajiOptions::default();
    let explicit_xtu = RomajiOptions {
        sokuon_explicit: Some("xtu"),
        ..RomajiOptions::default()
    };

    assert_eq!(kana_to_romaji("きって", hep), "kitte");
    assert_eq!(kana_to_romaji("きって", explicit_xtu), "kixtute");
    assert_eq!(kana_to_romaji("こっち", hep), "kocchi");
    assert_eq!(kana_to_romaji("まっしろ", hep), "masshiro");
    assert_eq!(kana_to_romaji("ファイル", hep), "fairu");
    assert_eq!(kana_to_romaji("パーティ", hep), "paati");
    assert_eq!(kana_to_romaji("ヴァイオリン", hep), "vaiorin");
    assert_eq!(kana_to_romaji("サーバー", hep), "saabaa");
}

#[test]
fn test_dict_longest_match_and_strict_kanji() {
    let mut trie = ReadingTrie::with_builtin();
    let chars: Vec<char> = "日本語".chars().collect();
    let m = trie.longest_match(&chars, 0);
    assert_eq!(m, Some((3, "にほんご")));

    // Load a synthetic 2-column TSV entry via insert
    assert!(trie.insert("高速化", "コウソクカ"));
    let chars2: Vec<char> = "高速化".chars().collect();
    assert_eq!(trie.longest_match(&chars2, 0), Some((3, "こうそくか")));

    let strict_aligner = ReadingAligner::new(
        ReadingTrie::with_builtin(),
        AlignConfig { strict_kanji: true },
    );
    // Built-in word succeeds
    assert!(strict_aligner.align_clause("日本語").is_some());
    // Pure Kana + ASCII succeeds
    assert!(strict_aligner.align_clause("こんにちはRust").is_some());
    // Rare/unknown Kanji rejected in strict mode (never emits bogus reading)
    assert!(strict_aligner.align_clause("鬱").is_none());

    let lenient_aligner = ReadingAligner::new(
        ReadingTrie::with_builtin(),
        AlignConfig {
            strict_kanji: false,
        },
    );
    let lenient = lenient_aligner
        .align_clause("鬱")
        .expect("lenient allows unknown kanji");
    assert!(lenient.had_unknown_kanji);
}

#[test]
fn test_all_corruption_modes_and_qwerty_neighbors() {
    assert!(!noise::qwerty_neighbors('a').is_empty());
    assert!(!noise::qwerty_neighbors('m').is_empty());
    assert!(noise::qwerty_neighbors(' ').is_empty());

    let aligner = ReadingAligner::with_builtin(AlignConfig { strict_kanji: true });
    let aligned = aligner.align_clause("こんにちは").expect("aligns");
    let weights = CurriculumWeights::default();

    for mode in [
        CorruptionMode::FullRomaji,
        CorruptionMode::PartialVowelOmission,
        CorruptionMode::ConsonantSkeleton,
        CorruptionMode::QwertyNoise,
    ] {
        let mut rng = Xorshift64Star::new(12345);
        let out = corrupt_clause(&aligned, mode, &weights, &mut rng);
        assert!(!out.is_empty(), "mode {:?} produced empty output", mode);
    }

    // Consonant skeleton shortens full romaji
    let morae = kana_to_morae("こんにちは", RomajiOptions::default());
    let mut rng_skel = Xorshift64Star::new(7);
    let skel = noise::apply_consonant_skeleton(&morae, &mut rng_skel);
    assert!(skel.len() < morae.join("").len());
}

#[test]
fn test_deterministic_reproducibility_for_fixed_seed() {
    let aligner = ReadingAligner::with_builtin(AlignConfig { strict_kanji: true });
    let weights = CurriculumWeights::default();
    let cfg = SplitConfig::default();
    let sample = "こんにちは、日本語とRust。";

    let mut out1 = Vec::new();
    let mut stats1 = GenerationStats::default();
    let mut rng1 = Xorshift64Star::new(999);
    process_raw_text(
        sample,
        &aligner,
        cfg,
        &weights,
        &mut rng1,
        &mut out1,
        &mut stats1,
    );

    let mut out2 = Vec::new();
    let mut stats2 = GenerationStats::default();
    let mut rng2 = Xorshift64Star::new(999);
    process_raw_text(
        sample,
        &aligner,
        cfg,
        &weights,
        &mut rng2,
        &mut out2,
        &mut stats2,
    );

    assert_eq!(out1, out2);
    assert_eq!(stats1, stats2);
}

#[test]
fn test_stream_framing_and_validation() {
    let mut buf = Vec::new();
    write_record(&mut buf, "knncw", "こんにちは");
    write_record(&mut buf, "Rust\x1C\x1D\x1E\x1F", "Rust");

    assert_eq!(buf[0], TOK_IN);
    assert!(buf.contains(&TOK_OUT));
    assert_eq!(*buf.last().unwrap(), TOK_COMMIT);

    let count = validate_stream(&buf).expect("valid stream");
    assert_eq!(count, 2);

    let records = parse_stream(&buf).expect("parses");
    assert_eq!(records[0].input, "knncw");
    assert_eq!(records[0].output, "こんにちは");
    assert_eq!(records[1].input, "Rust");
    assert_eq!(records[1].output, "Rust");

    let inspected = format_inspect(&buf, Some(1)).expect("inspects");
    assert!(inspected.contains("<IN> knncw <OUT> こんにちは <COMMIT>"));

    // Corrupt framing should fail validation
    let bad = vec![TOK_IN, b'a', TOK_COMMIT];
    assert!(validate_stream(&bad).is_err());

    // Invalid UTF-8 inside <OUT>..<COMMIT> should fail validation
    let bad_utf8 = vec![TOK_IN, b'a', TOK_OUT, 0xFF, 0xFE, TOK_COMMIT];
    assert!(validate_stream(&bad_utf8).is_err());
}

#[test]
fn test_splitter_sanitizes_control_bytes_and_preserves_ascii() {
    let raw = "a\x1Cb\x1Dc\x1Ed\x1Fe、snake_caseとCamelCase";
    let clauses = split_clauses(raw, SplitConfig::default());
    assert_eq!(clauses.len(), 2);
    assert_eq!(clauses[0], "abcde");
    assert_eq!(clauses[1], "snake_caseとCamelCase");
}

#[test]
fn test_tsv_pipeline_and_csv_dict_loader() {
    let aligner = ReadingAligner::with_builtin(AlignConfig { strict_kanji: true });
    let weights = CurriculumWeights::default();
    let mut rng = Xorshift64Star::new(2026);
    let mut out = Vec::new();
    let mut stats = GenerationStats::default();

    process_tsv_text(
        "日本語\tニホンゴ\nこんにちは\tコンニチハ\n",
        &aligner,
        &weights,
        &mut rng,
        &mut out,
        &mut stats,
    );
    assert_eq!(stats.emitted_records, 2);
    assert_eq!(validate_stream(&out).unwrap(), 2);
}
