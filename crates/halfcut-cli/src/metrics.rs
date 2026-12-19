//! Evaluation metrics: Levenshtein CER in Unicode scalar values and latency percentiles.

/// Computes the Levenshtein edit distance between two strings in `char` units.
pub fn levenshtein_chars(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();

    if a_chars.is_empty() {
        return b_chars.len();
    }
    if b_chars.is_empty() {
        return a_chars.len();
    }

    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];

    for (i, &ac) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &bc) in b_chars.iter().enumerate() {
            let cost = usize::from(ac != bc);
            let del = prev[j + 1] + 1;
            let ins = curr[j] + 1;
            let sub = prev[j] + cost;
            curr[j + 1] = del.min(ins).min(sub);
        }
        std::mem::swap(&mut prev, &mut curr);
    }

    prev[b_chars.len()]
}

/// Computes aggregate Character Error Rate (`total_edits / total_ref_chars`).
/// Returns `0.0` when both sides are empty, or `1.0` when reference is empty and hypothesis is not.
#[cfg(test)]
pub fn character_error_rate(reference: &str, hypothesis: &str) -> f64 {
    let ref_len = reference.chars().count();
    if ref_len == 0 {
        return if hypothesis.is_empty() { 0.0 } else { 1.0 };
    }
    levenshtein_chars(reference, hypothesis) as f64 / ref_len as f64
}

/// Computes the nearest-rank percentile `p` in `[0.0, 100.0]` over latency samples in ms.
pub fn percentile_ms(samples_ms: &[f64], p: f64) -> f64 {
    if samples_ms.is_empty() {
        return 0.0;
    }
    let mut sorted = samples_ms.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));

    let clamped = p.clamp(0.0, 100.0);
    if clamped == 0.0 {
        return sorted[0];
    }
    let rank = ((clamped / 100.0) * sorted.len() as f64).ceil() as usize;
    let idx = rank.saturating_sub(1).min(sorted.len() - 1);
    sorted[idx]
}

/// Summary of per-keystroke latency percentiles in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LatencyStats {
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
}

impl LatencyStats {
    pub fn from_samples(samples_ms: &[f64]) -> Self {
        Self {
            p50_ms: percentile_ms(samples_ms, 50.0),
            p95_ms: percentile_ms(samples_ms, 95.0),
            p99_ms: percentile_ms(samples_ms, 99.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cer_and_latency_percentiles() {
        assert_eq!(character_error_rate("日本語", "日本語"), 0.0);
        assert!((character_error_rate("日本語", "日本") - (1.0 / 3.0)).abs() < 1e-9);
        assert_eq!(character_error_rate("", ""), 0.0);
        assert_eq!(character_error_rate("", "a"), 1.0);
        let stats = LatencyStats::from_samples(&[1.0, 2.0, 3.0, 4.0, 10.0]);
        assert_eq!(stats.p50_ms, 3.0);
        assert_eq!(stats.p99_ms, 10.0);
    }
}
