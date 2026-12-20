#![forbid(unsafe_code)]

use std::env;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process;

use halfcut_datagen::{
    AlignConfig, CurriculumWeights, GenerationStats, ReadingAligner, ReadingTrie, SplitConfig,
    Xorshift64Star, format_inspect, process_raw_text, process_tsv_text, validate_stream,
};

fn print_usage() {
    eprintln!(
        "halfcut-datagen — deterministic training stream generator for Halfcut IME

USAGE:
  halfcut-datagen [generate] --input <path> [--input <path>...] --output <path> [OPTIONS]
  halfcut-datagen inspect <stream_file> [--limit <n>]
  halfcut-datagen validate <stream_file>

OPTIONS (generate):
  --input <path>              Input raw UTF-8 text or TSV file (repeatable)
  --output <path>             Output binary .hcstream file
  --dict <path>               MeCab/IPADIC CSV or 2-column TSV dictionary (repeatable)
  --tsv                       Treat input files as pre-annotated (surface\\treading) TSV
  --seed <u64>                PRNG seed for reproducibility (default: 42)
  --strict-kanji [true|false] Skip clauses with unaligned Kanji (default: true)
  --no-strict-kanji           Allow clauses with unaligned Kanji (passes literal char)
  --weights <f,p,s,q>         Mode weights: full,partial,skeleton,qwerty (default: 20,35,30,15)
  --min-chars <n>             Minimum clause length in chars (default: 1)
  --max-chars <n>             Maximum clause length in chars (default: 48)
  --stats-json <path>         Optional path to write JSON coverage/curriculum manifest
  -h, --help                  Show this help message"
    );
}

#[derive(Debug)]
struct GenerateArgs {
    inputs: Vec<PathBuf>,
    output: PathBuf,
    dicts: Vec<PathBuf>,
    tsv: bool,
    seed: u64,
    strict_kanji: bool,
    weights: CurriculumWeights,
    split_cfg: SplitConfig,
    stats_json: Option<PathBuf>,
}

fn parse_generate_args(args: &[String]) -> Result<GenerateArgs, String> {
    let mut inputs = Vec::new();
    let mut output: Option<PathBuf> = None;
    let mut dicts = Vec::new();
    let mut tsv = false;
    let mut seed = 42u64;
    let mut strict_kanji = true;
    let mut weights = CurriculumWeights::default();
    let mut split_cfg = SplitConfig::default();
    let mut stats_json: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--input" | "-i" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --input")?;
                inputs.push(PathBuf::from(val));
            }
            "--output" | "-o" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --output")?;
                output = Some(PathBuf::from(val));
            }
            "--dict" | "-d" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --dict")?;
                dicts.push(PathBuf::from(val));
            }
            "--tsv" => tsv = true,
            "--seed" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --seed")?;
                seed = val
                    .parse::<u64>()
                    .map_err(|_| format!("invalid --seed '{}'", val))?;
            }
            "--strict-kanji" => {
                if let Some(next) = args.get(i + 1) {
                    if next == "true" {
                        strict_kanji = true;
                        i += 1;
                    } else if next == "false" {
                        strict_kanji = false;
                        i += 1;
                    } else {
                        strict_kanji = true;
                    }
                } else {
                    strict_kanji = true;
                }
            }
            "--no-strict-kanji" => strict_kanji = false,
            "--weights" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --weights")?;
                weights = CurriculumWeights::parse(val)?;
            }
            "--min-chars" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --min-chars")?;
                split_cfg.min_chars = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --min-chars '{}'", val))?;
            }
            "--max-chars" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --max-chars")?;
                split_cfg.max_chars = val
                    .parse::<usize>()
                    .map_err(|_| format!("invalid --max-chars '{}'", val))?;
            }
            "--stats-json" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --stats-json")?;
                stats_json = Some(PathBuf::from(val));
            }
            "-h" | "--help" => {
                print_usage();
                process::exit(0);
            }
            other => {
                return Err(format!("unknown argument: {}", other));
            }
        }
        i += 1;
    }

    if inputs.is_empty() {
        return Err("at least one --input <path> is required".to_string());
    }
    let output = output.ok_or("--output <path> is required")?;
    if split_cfg.min_chars == 0 || split_cfg.min_chars > split_cfg.max_chars {
        return Err("invalid clause length bounds (--min-chars / --max-chars)".to_string());
    }

    Ok(GenerateArgs {
        inputs,
        output,
        dicts,
        tsv,
        seed,
        strict_kanji,
        weights,
        split_cfg,
        stats_json,
    })
}

fn run_generate(args: GenerateArgs) -> io::Result<()> {
    let mut trie = ReadingTrie::with_builtin();
    for dict_path in &args.dicts {
        let count = trie.load_file(dict_path)?;
        eprintln!(
            "loaded {} entries from dictionary {}",
            count,
            dict_path.display()
        );
    }

    let aligner = ReadingAligner::new(
        trie,
        AlignConfig {
            strict_kanji: args.strict_kanji,
        },
    );
    let mut rng = Xorshift64Star::new(args.seed);
    let mut out_bytes: Vec<u8> = Vec::new();
    let mut stats = GenerationStats::default();

    for input_path in &args.inputs {
        let content = fs::read_to_string(input_path)?;
        if args.tsv {
            process_tsv_text(
                &content,
                &aligner,
                &args.weights,
                &mut rng,
                &mut out_bytes,
                &mut stats,
            );
        } else {
            process_raw_text(
                &content,
                &aligner,
                args.split_cfg,
                &args.weights,
                &mut rng,
                &mut out_bytes,
                &mut stats,
            );
        }
    }

    let mut out_file = File::create(&args.output)?;
    out_file.write_all(&out_bytes)?;

    if let Some(stats_path) = &args.stats_json {
        fs::write(stats_path, stats.to_json())?;
    }

    eprintln!(
        "generated {} records ({} bytes) from {} clauses ({:.2}% coverage, {} skipped unknown kanji)",
        stats.emitted_records,
        stats.output_bytes,
        stats.total_clauses,
        stats.coverage_percent(),
        stats.skipped_unknown_kanji
    );

    Ok(())
}

fn run_inspect(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        return Err("inspect requires a <stream_file> argument".to_string());
    }
    let path = &args[0];
    let mut limit: Option<usize> = None;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" | "-n" => {
                i += 1;
                let val = args.get(i).ok_or("missing value for --limit")?;
                limit = Some(
                    val.parse::<usize>()
                        .map_err(|_| format!("invalid --limit '{}'", val))?,
                );
            }
            other => return Err(format!("unknown inspect argument: {}", other)),
        }
        i += 1;
    }

    let bytes = fs::read(path).map_err(|e| format!("failed to read {}: {}", path, e))?;
    let formatted = format_inspect(&bytes, limit).map_err(|e| e.to_string())?;
    print!("{}", formatted);
    Ok(())
}

fn run_validate(args: &[String]) -> Result<(), String> {
    let path = args
        .first()
        .ok_or("validate requires a <stream_file> argument")?;
    let bytes = fs::read(path).map_err(|e| format!("failed to read {}: {}", path, e))?;
    let count = validate_stream(&bytes).map_err(|e| e.to_string())?;
    println!("OK: {} valid records ({} bytes)", count, bytes.len());
    Ok(())
}

fn main() {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    if raw_args.is_empty() || raw_args[0] == "-h" || raw_args[0] == "--help" {
        print_usage();
        return;
    }

    let result = match raw_args[0].as_str() {
        "generate" => parse_generate_args(&raw_args[1..])
            .and_then(|a| run_generate(a).map_err(|e| e.to_string())),
        "inspect" => run_inspect(&raw_args[1..]),
        "validate" => run_validate(&raw_args[1..]),
        _ => {
            parse_generate_args(&raw_args).and_then(|a| run_generate(a).map_err(|e| e.to_string()))
        }
    };

    if let Err(err) = result {
        eprintln!("error: {}", err);
        process::exit(1);
    }
}
