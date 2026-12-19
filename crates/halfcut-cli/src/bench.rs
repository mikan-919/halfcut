//! Built-in 4-category benchmark suite measuring CER and p50/p95/p99 per-keystroke latency.

use std::time::Instant;

use halfcut_engine::{ConvertOptions, HalfcutEngine};

use crate::metrics::{LatencyStats, levenshtein_chars};

#[derive(Clone, Copy, Debug)]
pub struct BenchCase {
    pub raw_keys: &'static str,
    pub expected: &'static str,
}

#[derive(Clone, Debug)]
pub struct CategoryReport {
    pub name: &'static str,
    pub cases: usize,
    pub cer: f64,
    pub latency: LatencyStats,
}

pub const BENCH_CATEGORIES: &[(&str, &[BenchCase])] = &[
    (
        "Standard Romaji",
        &[
            BenchCase {
                raw_keys: "konnichiwa",
                expected: "こんにちは",
            },
            BenchCase {
                raw_keys: "nihongo",
                expected: "日本語",
            },
            BenchCase {
                raw_keys: "toukyou",
                expected: "東京",
            },
            BenchCase {
                raw_keys: "arigatou",
                expected: "ありがとう",
            },
        ],
    ),
    (
        "Partial Vowel Omission",
        &[
            BenchCase {
                raw_keys: "knnchwa",
                expected: "こんにちは",
            },
            BenchCase {
                raw_keys: "nhng",
                expected: "日本語",
            },
            BenchCase {
                raw_keys: "tkyo",
                expected: "東京",
            },
            BenchCase {
                raw_keys: "argto",
                expected: "ありがとう",
            },
        ],
    ),
    (
        "Pure Consonant Skeleton",
        &[
            BenchCase {
                raw_keys: "knnchw",
                expected: "こんにちは",
            },
            BenchCase {
                raw_keys: "nhng",
                expected: "日本語",
            },
            BenchCase {
                raw_keys: "tky",
                expected: "東京",
            },
            BenchCase {
                raw_keys: "rgtn",
                expected: "ありがとう",
            },
        ],
    ),
    (
        "Adjacent-Key QWERTY Typos",
        &[
            BenchCase {
                raw_keys: "konnichiea",
                expected: "こんにちは",
            },
            BenchCase {
                raw_keys: "nihingo",
                expected: "日本語",
            },
            BenchCase {
                raw_keys: "toujyou",
                expected: "東京",
            },
            BenchCase {
                raw_keys: "arigayou",
                expected: "ありがとう",
            },
        ],
    ),
];

/// Runs the 4-category benchmark for `iters` iterations per category and returns per-category reports.
pub fn run_benchmark(engine: &HalfcutEngine, iters: usize, top_k: usize) -> Vec<CategoryReport> {
    let iters = iters.max(1);
    let opts = ConvertOptions {
        top_k: top_k.max(1),
        max_output_bytes: 32,
        ..ConvertOptions::default()
    };
    let mut reports = Vec::with_capacity(BENCH_CATEGORIES.len());

    for &(name, cases) in BENCH_CATEGORIES {
        let mut total_edits = 0usize;
        let mut total_ref_chars = 0usize;
        let mut per_key_ms = Vec::with_capacity(iters * cases.len());
        let mut eng = engine.clone();

        for iter in 0..iters {
            for case in cases {
                let start = Instant::now();
                let cands = eng.convert_preedit(case.raw_keys.as_bytes(), &opts);
                let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
                let keys = case.raw_keys.chars().count().max(1) as f64;
                per_key_ms.push(elapsed_ms / keys);

                if iter == 0 {
                    let top = cands.first().map(|c| c.text.as_str()).unwrap_or("");
                    total_edits += levenshtein_chars(case.expected, top);
                    total_ref_chars += case.expected.chars().count();
                }
            }
        }

        let cer = if total_ref_chars == 0 {
            0.0
        } else {
            total_edits as f64 / total_ref_chars as f64
        };

        reports.push(CategoryReport {
            name,
            cases: cases.len(),
            cer,
            latency: LatencyStats::from_samples(&per_key_ms),
        });
    }

    reports
}
