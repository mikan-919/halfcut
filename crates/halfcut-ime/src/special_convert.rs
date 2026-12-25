#![forbid(unsafe_code)]

//! Dynamic special conversions with zero external dependencies:
//! - Local timezone detection (`HALFCUT_TZ_OFFSET_SECS` -> Linux `/etc/localtime` TZif -> JST fallback)
//! - Date & time conversion (`きょう`, `あした`, `きのう`, `あさって`, `おととい`, `ことし`, `らいねん`, `きょねん`, `いま`, `じこく`)
//!   with exact Howard Hinnant Gregorian calendar & Japanese era (令和/平成/昭和) calculation
//! - Safe recursive-descent arithmetic evaluator (`=1+2*3`, `=(100+25)*1.1`, `=2^10`, etc.)
//! - Unicode code point input (`u+XXXX` / `U+XXXXX`)
//! - Japanese postal code lookup (`NNN-NNNN`, built-in 130+ entries + external TSV support)
//! - Emoji, kaomoji, and symbol candidates

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

const JST_OFFSET_SECS: i32 = 9 * 3600;
const MAX_CALC_INPUT_LEN: usize = 256;
const MAX_CALC_PAREN_DEPTH: usize = 64;
const SECONDS_PER_DAY: i64 = 86_400;

/// A dynamically generated special conversion candidate with a short UI annotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpecialCandidate {
    pub surface: String,
    pub annotation: String,
}

impl SpecialCandidate {
    #[inline]
    fn new(surface: impl Into<String>, annotation: impl Into<String>) -> Self {
        Self {
            surface: surface.into(),
            annotation: annotation.into(),
        }
    }
}

/// Detects the local UTC offset in seconds east of UTC.
/// Order:
/// 1. `HALFCUT_TZ_OFFSET_SECS` environment variable (validated to `-14h..=+14h`)
/// 2. Linux `/etc/localtime` TZif binary (transition table + trailing POSIX TZ string)
/// 3. Fallback to JST (`+32400`)
pub fn detect_local_tz_offset_secs() -> i32 {
    if let Ok(raw) = std::env::var("HALFCUT_TZ_OFFSET_SECS")
        && let Ok(secs) = raw.trim().parse::<i32>()
        && (-14 * 3600..=14 * 3600).contains(&secs)
    {
        return secs;
    }

    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    if let Ok(bytes) = fs::read("/etc/localtime")
        && let Some(offset) = parse_tzif_offset_secs(&bytes, now_secs)
        && (-14 * 3600..=14 * 3600).contains(&offset)
    {
        return offset;
    }

    JST_OFFSET_SECS
}

/// Parses a TZif (v1/v2/v3) binary buffer to determine the UTC offset in seconds east of UTC
/// at `unix_secs`. Pure safe Rust with strict bounds checks.
pub fn parse_tzif_offset_secs(data: &[u8], unix_secs: i64) -> Option<i32> {
    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let read_be_u32 = |off: usize| -> Option<usize> {
        let slice = data.get(off..off + 4)?;
        Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]) as usize)
    };
    let read_be_i32 = |off: usize| -> Option<i32> {
        let slice = data.get(off..off + 4)?;
        Some(i32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
    };
    let read_be_i64 = |off: usize| -> Option<i64> {
        let slice = data.get(off..off + 8)?;
        Some(i64::from_be_bytes([
            slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
        ]))
    };

    let parse_block = |hdr_off: usize, time_size: usize| -> Option<(Option<i32>, usize)> {
        if data.get(hdr_off..hdr_off + 4)? != b"TZif" {
            return None;
        }
        let isutcnt = read_be_u32(hdr_off + 20)?;
        let isstdcnt = read_be_u32(hdr_off + 24)?;
        let leapcnt = read_be_u32(hdr_off + 28)?;
        let timecnt = read_be_u32(hdr_off + 32)?;
        let typecnt = read_be_u32(hdr_off + 36)?;
        let charcnt = read_be_u32(hdr_off + 40)?;
        if typecnt == 0 {
            return None;
        }

        let trans_off = hdr_off.checked_add(44)?;
        let trans_len = timecnt.checked_mul(time_size)?;
        let idx_off = trans_off.checked_add(trans_len)?;
        let ttinfo_off = idx_off.checked_add(timecnt)?;
        let ttinfo_len = typecnt.checked_mul(6)?;
        let abbr_off = ttinfo_off.checked_add(ttinfo_len)?;
        let leap_off = abbr_off.checked_add(charcnt)?;
        let leap_entry_size = time_size.checked_add(4)?;
        let isstd_off = leap_off.checked_add(leapcnt.checked_mul(leap_entry_size)?)?;
        let isut_off = isstd_off.checked_add(isstdcnt)?;
        let block_end = isut_off.checked_add(isutcnt)?;
        if block_end > data.len() {
            return None;
        }

        // Determine active ttinfo index at `unix_secs`
        let mut active_type_idx: Option<usize> = None;
        for t in 0..timecnt {
            let t_pos = trans_off + t * time_size;
            let trans_time = if time_size == 8 {
                read_be_i64(t_pos)?
            } else {
                read_be_i32(t_pos)? as i64
            };
            if trans_time <= unix_secs {
                active_type_idx = Some(*data.get(idx_off + t)? as usize);
            } else {
                break;
            }
        }
        let type_idx = match active_type_idx {
            Some(i) if i < typecnt => i,
            _ => {
                // Default to first standard type, or index 0
                0
            }
        };
        let utoff = read_be_i32(ttinfo_off + type_idx * 6)?;
        Some((Some(utoff), block_end))
    };

    let (v1_off, v1_end) = parse_block(0, 4)?;
    if version == b'2' || version == b'3' {
        let (v2_off, v2_end) = parse_block(v1_end, 8)?;
        // Check trailing newline-delimited POSIX TZ string (e.g. "\nJST-9\n").
        if let Some(footer) = data.get(v2_end..)
            && let Ok(text) = std::str::from_utf8(footer)
        {
            let trimmed = text.trim_matches(|c| c == '\n' || c == '\r');
            // If fixed offset POSIX TZ (no DST rule after comma), use it directly.
            if !trimmed.is_empty()
                && !trimmed.contains(',')
                && let Some(posix_off) = parse_simple_posix_tz_offset(trimmed)
            {
                return Some(posix_off);
            }
        }
        return v2_off.or(v1_off);
    }
    v1_off
}

/// Parses a fixed-offset POSIX TZ string (e.g. `JST-9`, `UTC0`, `EST5`, `IST-5:30`, `<+09>-9`).
/// POSIX sign convention is inverted relative to ISO/UTC (`-9` means UTC+9 => `+32400`).
fn parse_simple_posix_tz_offset(tz: &str) -> Option<i32> {
    let bytes = tz.as_bytes();
    let mut i = 0usize;
    if bytes.get(i) == Some(&b'<') {
        i += 1;
        while i < bytes.len() && bytes[i] != b'>' {
            i += 1;
        }
        if bytes.get(i) != Some(&b'>') {
            return None;
        }
        i += 1;
    } else {
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
    }
    let rest = tz.get(i..)?;
    if rest.is_empty() {
        return None;
    }
    let (neg, rest) = if let Some(r) = rest.strip_prefix('-') {
        (true, r)
    } else if let Some(r) = rest.strip_prefix('+') {
        (false, r)
    } else {
        (false, rest)
    };
    let mut parts = rest.split(':');
    let hours: i32 = parts.next()?.parse().ok()?;
    let mins: i32 = parts.next().map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    let secs: i32 = parts.next().map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    if parts.next().is_some() || !(0..=24).contains(&hours) || !(0..60).contains(&mins) || !(0..60).contains(&secs) {
        return None;
    }
    let total = hours * 3600 + mins * 60 + secs;
    // POSIX TZ offset is west of UTC, so negate to get east-of-UTC offset.
    Some(if neg { total } else { -total })
}

/// Generates dynamic special conversion candidates for `raw_preedit` / `yomi_hira`
/// using the current wall-clock time and `tz_offset_secs` (seconds east of UTC).
pub fn special_candidates(
    raw_preedit: &str,
    yomi_hira: &str,
    tz_offset_secs: i32,
) -> Vec<SpecialCandidate> {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    special_candidates_at_unix_secs(raw_preedit, yomi_hira, now_secs, tz_offset_secs)
}

/// Deterministic variant of [`special_candidates`] accepting an explicit Unix timestamp.
pub fn special_candidates_at_unix_secs(
    raw_preedit: &str,
    yomi_hira: &str,
    unix_secs: i64,
    tz_offset_secs: i32,
) -> Vec<SpecialCandidate> {
    let mut out = Vec::new();
    let raw_t = raw_preedit.trim();
    let yomi_t = yomi_hira.trim();

    // 1. Calculator (`=expr`)
    if let Some(expr) = raw_t.strip_prefix('=') {
        out.extend(eval_calc_candidates(expr));
    }

    // 2. Unicode code point (`u+XXXX` / `U+XXXXX`)
    if let Some(cand) = parse_unicode_candidate(raw_t) {
        out.push(cand);
    }

    // 3. Postal code (`NNN-NNNN`, `〒NNN-NNNN`, or 7 ASCII digits)
    out.extend(lookup_postal_code(raw_t, &[]));

    // 4. Date & time conversion
    let local_secs = unix_secs.saturating_add(tz_offset_secs as i64);
    let local_days = local_secs.div_euclid(SECONDS_PER_DAY);
    let secs_in_day = local_secs.rem_euclid(SECONDS_PER_DAY);
    out.extend(date_time_candidates(yomi_t, raw_t, local_days, secs_in_day));

    // 5. Emoji, kaomoji, and symbol candidates
    out.extend(emoji_symbol_candidates(yomi_t, raw_t));

    // Deduplicate while preserving order
    let mut deduped: Vec<SpecialCandidate> = Vec::with_capacity(out.len());
    for c in out {
        if !deduped.iter().any(|e| e.surface == c.surface) {
            deduped.push(c);
        }
    }
    deduped
}

/// Howard Hinnant's `civil_from_days`: converts days since 1970-01-01 to `(year, month, day)`.
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year as i32, m as u32, d as u32)
}

/// Returns the Japanese weekday character (`日`, `月`, `火`, `水`, `木`, `金`, `土`) for `days` since 1970-01-01.
#[inline]
pub const fn weekday_ja(days: i64) -> &'static str {
    // 1970-01-01 was Thursday (index 4).
    const NAMES: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
    NAMES[(days + 4).rem_euclid(7) as usize]
}

/// Formats a Gregorian `(year, month, day)` as a Japanese era year string (`令和8年`, `平成31年`, `昭和64年`).
pub fn format_wareki_year(year: i32, month: u32, day: u32) -> Option<String> {
    let ymd = (year, month, day);
    let (era, start_year) = if ymd >= (2019, 5, 1) {
        ("令和", 2019)
    } else if ymd >= (1989, 1, 8) {
        ("平成", 1989)
    } else if ymd >= (1926, 12, 25) {
        ("昭和", 1926)
    } else {
        return None;
    };
    let era_year = year - start_year + 1;
    if era_year == 1 {
        Some(format!("{era}元年"))
    } else {
        Some(format!("{era}{era_year}年"))
    }
}

fn format_date_candidates(days: i64) -> Vec<SpecialCandidate> {
    let (y, m, d) = civil_from_days(days);
    let wd = weekday_ja(days);
    let mut out = vec![
        SpecialCandidate::new(format!("{y}年{m}月{d}日"), "[日付]"),
        SpecialCandidate::new(format!("{y}/{m:02}/{d:02}"), "[日付]"),
        SpecialCandidate::new(format!("{y}-{m:02}-{d:02}"), "[日付]"),
    ];
    if let Some(wareki_y) = format_wareki_year(y, m, d) {
        out.push(SpecialCandidate::new(format!("{wareki_y}{m}月{d}日"), "[日付]"));
    }
    out.push(SpecialCandidate::new(format!("{m}月{d}日({wd})"), "[日付]"));
    out
}

fn format_year_candidates(year: i32) -> Vec<SpecialCandidate> {
    let mut out = vec![SpecialCandidate::new(format!("{year}年"), "[日付]")];
    if let Some(wareki) = format_wareki_year(year, 12, 31) {
        out.push(SpecialCandidate::new(wareki, "[日付]"));
    }
    out
}

fn date_time_candidates(
    yomi_t: &str,
    raw_t: &str,
    local_days: i64,
    secs_in_day: i64,
) -> Vec<SpecialCandidate> {
    let key = if !yomi_t.is_empty() { yomi_t } else { raw_t };
    let (y, _, _) = civil_from_days(local_days);
    let hour = secs_in_day / 3600;
    let minute = (secs_in_day % 3600) / 60;
    let second = secs_in_day % 60;

    match key {
        "きょう" | "今日" | "ひづけ" | "日付" => format_date_candidates(local_days),
        "あした" | "あす" | "明日" => format_date_candidates(local_days + 1),
        "あさって" | "明後日" => format_date_candidates(local_days + 2),
        "きのう" | "昨日" => format_date_candidates(local_days - 1),
        "おととい" | "一昨日" => format_date_candidates(local_days - 2),
        "ことし" | "今年" => format_year_candidates(y),
        "らいねん" | "来年" => format_year_candidates(y + 1),
        "きょねん" | "去年" => format_year_candidates(y - 1),
        "いま" | "じこく" | "時刻" | "じかん" | "時間" => vec![
            SpecialCandidate::new(format!("{hour:02}:{minute:02}"), "[時刻]"),
            SpecialCandidate::new(format!("{hour}時{minute:02}分"), "[時刻]"),
            SpecialCandidate::new(format!("{hour:02}:{minute:02}:{second:02}"), "[時刻]"),
        ],
        _ => Vec::new(),
    }
}

/// Evaluates an arithmetic expression (without leading `=`) safely via recursive descent.
/// Supports `+`, `-`, `*`, `/`, `%`, `^`, unary `+`/`-`, and parentheses up to depth 64.
pub fn eval_calc_expression(expr: &str) -> Option<f64> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_CALC_INPUT_LEN {
        return None;
    }
    let mut parser = CalcParser {
        bytes: trimmed.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let val = parser.parse_expr()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() || !val.is_finite() {
        return None;
    }
    Some(if val == 0.0 { 0.0 } else { val })
}

fn eval_calc_candidates(expr: &str) -> Vec<SpecialCandidate> {
    let Some(val) = eval_calc_expression(expr) else {
        return Vec::new();
    };
    let formatted = format_number_clean(val);
    let mut out = vec![SpecialCandidate::new(formatted.clone(), "[計算]")];
    if let Some(comma) = format_with_thousands_commas(&formatted)
        && comma != formatted
    {
        out.push(SpecialCandidate::new(comma, "[計算]"));
    }
    out
}

fn format_number_clean(val: f64) -> String {
    if val.abs() < 1e15 && (val - val.round()).abs() < 1e-12 {
        let iv = val.round() as i64;
        return iv.to_string();
    }
    // Format with 10 decimal digits then strip trailing zeros to hide IEEE-754 noise (e.g. 0.1+0.2).
    let s = format!("{val:.10}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".to_string()
    } else {
        s.to_string()
    }
}

fn format_with_thousands_commas(num: &str) -> Option<String> {
    let (neg, unsigned) = match num.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, num),
    };
    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => (i, Some(f)),
        None => (unsigned, None),
    };
    if int_part.len() < 4 || !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut out = String::with_capacity(num.len() + int_part.len() / 3);
    if neg {
        out.push('-');
    }
    for (idx, b) in int_part.bytes().enumerate() {
        if idx > 0 && (int_part.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(b as char);
    }
    if let Some(f) = frac_part {
        out.push('.');
        out.push_str(f);
    }
    Some(out)
}

struct CalcParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl<'a> CalcParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn parse_expr(&mut self) -> Option<f64> {
        let mut acc = self.parse_term()?;
        while let Some(op) = self.peek() {
            match op {
                b'+' => {
                    self.pos += 1;
                    let rhs = self.parse_term()?;
                    acc += rhs;
                }
                b'-' => {
                    self.pos += 1;
                    let rhs = self.parse_term()?;
                    acc -= rhs;
                }
                _ => break,
            }
            if !acc.is_finite() {
                return None;
            }
        }
        Some(acc)
    }

    fn parse_term(&mut self) -> Option<f64> {
        let mut acc = self.parse_power()?;
        while let Some(op) = self.peek() {
            match op {
                b'*' => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    acc *= rhs;
                }
                b'/' => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    acc /= rhs;
                }
                b'%' => {
                    self.pos += 1;
                    let rhs = self.parse_power()?;
                    if rhs == 0.0 {
                        return None;
                    }
                    acc %= rhs;
                }
                _ => break,
            }
            if !acc.is_finite() {
                return None;
            }
        }
        Some(acc)
    }

    fn parse_power(&mut self) -> Option<f64> {
        let base = self.parse_unary()?;
        if self.peek() == Some(b'^') {
            self.pos += 1;
            let exp = self.parse_power()?;
            let res = base.powf(exp);
            if !res.is_finite() {
                return None;
            }
            Some(res)
        } else {
            Some(base)
        }
    }

    fn parse_unary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'+' => {
                self.pos += 1;
                self.parse_unary()
            }
            b'-' => {
                self.pos += 1;
                Some(-self.parse_unary()?)
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Option<f64> {
        match self.peek()? {
            b'(' => {
                if self.depth >= MAX_CALC_PAREN_DEPTH {
                    return None;
                }
                self.depth += 1;
                self.pos += 1;
                let v = self.parse_expr()?;
                if self.peek() != Some(b')') {
                    return None;
                }
                self.pos += 1;
                self.depth -= 1;
                Some(v)
            }
            b'0'..=b'9' | b'.' => self.parse_number(),
            _ => None,
        }
    }

    fn parse_number(&mut self) -> Option<f64> {
        self.skip_ws();
        let start = self.pos;
        let mut seen_digit = false;
        let mut seen_dot = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_digit() {
                seen_digit = true;
                self.pos += 1;
            } else if b == b'.' && !seen_dot {
                seen_dot = true;
                self.pos += 1;
            } else {
                break;
            }
        }
        if !seen_digit {
            return None;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        let val = s.parse::<f64>().ok()?;
        if val.is_finite() { Some(val) } else { None }
    }
}

/// Parses a Unicode code point literal (`u+XXXX` / `U+XXXXX`, 4..=6 hex digits).
pub fn parse_unicode_candidate(raw: &str) -> Option<SpecialCandidate> {
    let trimmed = raw.trim();
    let hex = trimmed
        .strip_prefix("u+")
        .or_else(|| trimmed.strip_prefix("U+"))?;
    if !(4..=6).contains(&hex.len()) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let cp = u32::from_str_radix(hex, 16).ok()?;
    let ch = char::from_u32(cp)?;
    Some(SpecialCandidate::new(
        ch.to_string(),
        format!("[Unicode U+{cp:04X}]"),
    ))
}

/// Parses an external postal code TSV (`NNN-NNNN<TAB>address` or `NNNNNNN<TAB>address`).
pub fn parse_postal_tsv(content: &str) -> Vec<(String, String)> {
    let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
    let mut out = Vec::new();
    for raw_line in content.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_code, raw_addr)) = line.split_once('\t') else {
            continue;
        };
        if let Some(code7) = normalize_postal_code7(raw_code.trim()) {
            let addr = raw_addr.trim();
            if !addr.is_empty() {
                out.push((code7, addr.to_string()));
            }
        }
    }
    out
}

/// Looks up a Japanese postal code (`NNN-NNNN`, `〒NNN-NNNN`, or `NNNNNNN`) in the built-in
/// table plus optional external TSV entries, and also offers the formatted `〒NNN-NNNN` candidate.
pub fn lookup_postal_code(raw: &str, extra_entries: &[(String, String)]) -> Vec<SpecialCandidate> {
    let trimmed = raw.trim();
    let has_marker = trimmed.starts_with('〒') || (trimmed.len() == 8 && trimmed.as_bytes()[3] == b'-');
    let Some(code7) = normalize_postal_code7(trimmed) else {
        return Vec::new();
    };
    let hyphenated = format!("{}-{}", &code7[..3], &code7[3..]);

    let mut out = Vec::new();
    for (k, addr) in extra_entries {
        if (k == &code7 || k == &hyphenated) && !out.iter().any(|c: &SpecialCandidate| c.surface == *addr) {
            out.push(SpecialCandidate::new(addr.clone(), "[郵便番号]"));
        }
    }
    for &(code, addr) in BUILTIN_POSTAL_CODES {
        if code == hyphenated && !out.iter().any(|c: &SpecialCandidate| c.surface == addr) {
            out.push(SpecialCandidate::new(addr, "[郵便番号]"));
        }
    }
    if has_marker || !out.is_empty() {
        out.push(SpecialCandidate::new(format!("〒{hyphenated}"), "[郵便番号]"));
    }
    out
}

fn normalize_postal_code7(raw: &str) -> Option<String> {
    let s = raw.strip_prefix('〒').unwrap_or(raw).trim();
    if s.len() == 8 && s.as_bytes()[3] == b'-' {
        let mut buf = String::with_capacity(7);
        buf.push_str(&s[..3]);
        buf.push_str(&s[4..]);
        if buf.bytes().all(|b| b.is_ascii_digit()) {
            return Some(buf);
        }
    } else if s.len() == 7 && s.bytes().all(|b| b.is_ascii_digit()) {
        return Some(s.to_string());
    }
    None
}

/// Built-in table of 130+ major Japanese postal codes (all 47 prefectural offices/capitals,
/// Tokyo 23 wards, major ordinance-designated cities, stations, airports, and central post offices).
const BUILTIN_POSTAL_CODES: &[(&str, &str)] = &[
    // Hokkaido
    ("060-0000", "北海道札幌市中央区"),
    ("060-8588", "北海道札幌市中央区北三条西"),
    ("060-0806", "北海道札幌市北区北六条西"),
    ("001-0000", "北海道札幌市北区"),
    ("062-0000", "北海道札幌市豊平区"),
    ("040-0000", "北海道函館市"),
    ("070-0000", "北海道旭川市"),
    ("066-0012", "北海道千歳市美々"),
    // Tohoku
    ("030-0801", "青森県青森市新町"),
    ("030-8570", "青森県青森市長島"),
    ("020-8570", "岩手県盛岡市内丸"),
    ("020-0034", "岩手県盛岡市盛岡駅前通"),
    ("980-0021", "宮城県仙台市青葉区中央"),
    ("980-8570", "宮城県仙台市青葉区本町"),
    ("980-0014", "宮城県仙台市青葉区本町"),
    ("010-8570", "秋田県秋田市山王"),
    ("990-8570", "山形県山形市松波"),
    ("960-8670", "福島県福島市杉妻町"),
    // Kanto (North)
    ("310-8555", "茨城県水戸市笠原町"),
    ("305-0031", "茨城県つくば市吾妻"),
    ("320-8501", "栃木県宇都宮市塙田"),
    ("371-8570", "群馬県前橋市大手町"),
    ("330-9301", "埼玉県さいたま市浦和区高砂"),
    ("330-0854", "埼玉県さいたま市大宮区桜木町"),
    ("260-8667", "千葉県千葉市中央区市場町"),
    ("260-0028", "千葉県千葉市中央区新町"),
    ("272-0021", "千葉県市川市八幡"),
    ("273-0005", "千葉県船橋市本町"),
    ("282-0004", "千葉県成田市古込"),
    ("279-0031", "千葉県浦安市舞浜"),
    // Tokyo 23 Wards & major hubs
    ("100-0001", "東京都千代田区千代田"),
    ("100-0005", "東京都千代田区丸の内"),
    ("100-0004", "東京都千代田区大手町"),
    ("100-0006", "東京都千代田区有楽町"),
    ("100-8994", "東京都千代田区丸の内"),
    ("101-0021", "東京都千代田区外神田"),
    ("101-0041", "東京都千代田区神田須田町"),
    ("102-0071", "東京都千代田区富士見"),
    ("103-0027", "東京都中央区日本橋"),
    ("104-0061", "東京都中央区銀座"),
    ("105-0011", "東京都港区芝公園"),
    ("105-0001", "東京都港区虎ノ門"),
    ("106-0032", "東京都港区六本木"),
    ("107-0062", "東京都港区南青山"),
    ("108-0075", "東京都港区港南"),
    ("110-0005", "東京都台東区上野"),
    ("111-0032", "東京都台東区浅草"),
    ("112-0002", "東京都文京区小石川"),
    ("113-0033", "東京都文京区本郷"),
    ("114-0002", "東京都北区王子"),
    ("115-0045", "東京都北区赤羽"),
    ("116-0013", "東京都荒川区西日暮里"),
    ("120-0034", "東京都足立区千住"),
    ("124-0012", "東京都葛飾区立石"),
    ("130-0022", "東京都墨田区江東橋"),
    ("131-0045", "東京都墨田区押上"),
    ("132-0031", "東京都江戸川区松島"),
    ("135-0064", "東京都江東区青海"),
    ("135-0091", "東京都港区台場"),
    ("140-0002", "東京都品川区東品川"),
    ("141-0021", "東京都品川区上大崎"),
    ("144-0041", "東京都大田区羽田空港"),
    ("150-0001", "東京都渋谷区神宮前"),
    ("150-0002", "東京都渋谷区渋谷"),
    ("150-0043", "東京都渋谷区道玄坂"),
    ("151-0053", "東京都渋谷区代々木"),
    ("153-0061", "東京都目黒区中目黒"),
    ("154-0004", "東京都世田谷区太子堂"),
    ("155-0031", "東京都世田谷区北沢"),
    ("158-0094", "東京都世田谷区玉川"),
    ("160-0022", "東京都新宿区新宿"),
    ("160-0023", "東京都新宿区西新宿"),
    ("163-8001", "東京都新宿区西新宿"),
    ("164-0001", "東京都中野区中野"),
    ("166-0004", "東京都杉並区阿佐谷南"),
    ("170-0013", "東京都豊島区東池袋"),
    ("171-0021", "東京都豊島区西池袋"),
    ("176-0012", "東京都練馬区豊玉北"),
    ("180-0004", "東京都武蔵野市吉祥寺本町"),
    ("190-0012", "東京都立川市曙町"),
    ("192-0083", "東京都八王子市旭町"),
    // Kanagawa
    ("231-8588", "神奈川県横浜市中区日本大通"),
    ("220-0011", "神奈川県横浜市西区高島"),
    ("220-0012", "神奈川県横浜市西区みなとみらい"),
    ("222-0033", "神奈川県横浜市港北区新横浜"),
    ("210-0007", "神奈川県川崎市川崎区駅前本町"),
    ("211-0004", "神奈川県川崎市中原区新丸子東"),
    ("248-0006", "神奈川県鎌倉市小町"),
    ("252-5277", "神奈川県相模原市中央区中央"),
    // Chubu / Hokuriku / Koshinetsu
    ("950-8570", "新潟県新潟市中央区新光町"),
    ("930-8501", "富山県富山市新総曲輪"),
    ("920-8580", "石川県金沢市鞍月"),
    ("910-8580", "福井県福井市大手"),
    ("400-8501", "山梨県甲府市丸の内"),
    ("380-8570", "長野県長野市大字南長野"),
    ("390-0815", "長野県松本市深志"),
    ("500-8570", "岐阜県岐阜市薮田南"),
    ("420-8601", "静岡県静岡市葵区追手町"),
    ("430-0926", "静岡県浜松市中央区砂山町"),
    ("460-8501", "愛知県名古屋市中区三の丸"),
    ("460-0008", "愛知県名古屋市中区栄"),
    ("450-0002", "愛知県名古屋市中村区名駅"),
    ("479-0881", "愛知県常滑市セントレア"),
    // Kansai
    ("514-8570", "三重県津市広明町"),
    ("520-8577", "滋賀県大津市京町"),
    ("602-8570", "京都府京都市上京区下立売通新町西入薮ノ内町"),
    ("600-8216", "京都府京都市下京区東塩小路町"),
    ("604-8006", "京都府京都市中京区河原町通"),
    ("530-0001", "大阪府大阪市北区梅田"),
    ("530-8201", "大阪府大阪市北区中之島"),
    ("540-8570", "大阪府大阪市中央区大手前"),
    ("542-0076", "大阪府大阪市中央区難波"),
    ("545-0052", "大阪府大阪市阿倍野区阿倍野筋"),
    ("556-0011", "大阪府大阪市浪速区難波中"),
    ("590-0078", "大阪府堺市堺区南瓦町"),
    ("598-0048", "大阪府泉佐野市泉州空港北"),
    ("650-8567", "兵庫県神戸市中央区下山手通"),
    ("650-0021", "兵庫県神戸市中央区三宮町"),
    ("670-0927", "兵庫県姫路市駅前町"),
    ("630-8501", "奈良県奈良市登大路町"),
    ("640-8585", "和歌山県和歌山市小松原通"),
    // Chugoku / Shikoku
    ("680-8570", "鳥取県鳥取市東町"),
    ("690-8501", "島根県松江市殿町"),
    ("700-8570", "岡山県岡山市北区内山下"),
    ("700-0024", "岡山県岡山市北区駅元町"),
    ("730-8511", "広島県広島市中区基町"),
    ("732-0822", "広島県広島市南区松原町"),
    ("753-8501", "山口県山口市滝町"),
    ("770-8570", "徳島県徳島市万代町"),
    ("760-8570", "香川県高松市番町"),
    ("790-8570", "愛媛県松山市一番町"),
    ("780-8570", "高知県高知市丸ノ内"),
    // Kyushu / Okinawa
    ("812-8577", "福岡県福岡市博多区東公園"),
    ("812-0012", "福岡県福岡市博多区博多駅中央街"),
    ("810-0001", "福岡県福岡市中央区天神"),
    ("802-0001", "福岡県北九州市小倉北区浅野"),
    ("840-8570", "佐賀県佐賀市城内"),
    ("850-8570", "長崎県長崎市尾上町"),
    ("862-8570", "熊本県熊本市中央区水前寺"),
    ("870-8501", "大分県大分市大手町"),
    ("880-8501", "宮崎県宮崎市橘通東"),
    ("890-8577", "鹿児島県鹿児島市鴨池新町"),
    ("900-8570", "沖縄県那覇市泉崎"),
    ("900-0015", "沖縄県那覇市久茂地"),
];

fn emoji_symbol_candidates(yomi_t: &str, raw_t: &str) -> Vec<SpecialCandidate> {
    let key = if !yomi_t.is_empty() { yomi_t } else { raw_t };
    let items: &[(&str, &str)] = match key {
        "えもじ" => &[
            ("😀", "[絵文字]"),
            ("😊", "[絵文字]"),
            ("😂", "[絵文字]"),
            ("🎉", "[絵文字]"),
            ("👍", "[絵文字]"),
            ("❤️", "[絵文字]"),
            ("🙏", "[絵文字]"),
            ("✨", "[絵文字]"),
        ],
        "わら" | "わらい" => &[
            ("😂", "[絵文字]"),
            ("🤣", "[絵文字]"),
            ("😄", "[絵文字]"),
            ("😆", "[絵文字]"),
            ("(笑)", "[記号]"),
            ("(￣▽￣)", "[顔文字]"),
            ("(*´艸`*)", "[顔文字]"),
        ],
        "うれ" | "うれしい" => &[
            ("😊", "[絵文字]"),
            ("🥰", "[絵文字]"),
            ("🎉", "[絵文字]"),
            ("(*^▽^*)", "[顔文字]"),
            ("ヽ(´▽｀)/", "[顔文字]"),
            ("(≧▽≦)", "[顔文字]"),
        ],
        "かな" | "かなしい" => &[
            ("😢", "[絵文字]"),
            ("😭", "[絵文字]"),
            ("🥺", "[絵文字]"),
            ("(；ω；)", "[顔文字]"),
            ("(´；ω；`)", "[顔文字]"),
        ],
        "おこ" | "おこる" => &[
            ("😠", "[絵文字]"),
            ("😡", "[絵文字]"),
            ("💢", "[絵文字]"),
            ("(`・ω・´)", "[顔文字]"),
            ("(｀へ´)", "[顔文字]"),
        ],
        "はーと" => &[
            ("❤️", "[絵文字]"),
            ("♡", "[記号]"),
            ("♥", "[記号]"),
            ("💕", "[絵文字]"),
            ("💖", "[絵文字]"),
            ("💙", "[絵文字]"),
            ("💚", "[絵文字]"),
        ],
        "ほし" => &[
            ("★", "[記号]"),
            ("☆", "[記号]"),
            ("⭐", "[絵文字]"),
            ("🌟", "[絵文字]"),
            ("✨", "[絵文字]"),
        ],
        "ちぇっく" => &[
            ("✅", "[絵文字]"),
            ("☑", "[記号]"),
            ("✓", "[記号]"),
            ("✔", "[記号]"),
            ("☐", "[記号]"),
        ],
        "まる" => &[
            ("○", "[記号]"),
            ("◯", "[記号]"),
            ("●", "[記号]"),
            ("◎", "[記号]"),
            ("⭕", "[絵文字]"),
        ],
        "ばつ" => &[
            ("×", "[記号]"),
            ("✕", "[記号]"),
            ("✖", "[記号]"),
            ("❌", "[絵文字]"),
        ],
        "さんかく" => &[
            ("△", "[記号]"),
            ("▲", "[記号]"),
            ("▽", "[記号]"),
            ("▼", "[記号]"),
            ("▷", "[記号]"),
            ("▶", "[記号]"),
        ],
        "しかく" => &[
            ("□", "[記号]"),
            ("■", "[記号]"),
            ("◇", "[記号]"),
            ("◆", "[記号]"),
        ],
        "やじるし" => &[
            ("→", "[記号]"),
            ("←", "[記号]"),
            ("↑", "[記号]"),
            ("↓", "[記号]"),
            ("⇒", "[記号]"),
            ("⇔", "[記号]"),
            ("↗", "[記号]"),
            ("↘", "[記号]"),
        ],
        "きごう" => &[
            ("※", "[記号]"),
            ("〒", "[記号]"),
            ("§", "[記号]"),
            ("¶", "[記号]"),
            ("†", "[記号]"),
            ("‡", "[記号]"),
            ("・", "[記号]"),
            ("…", "[記号]"),
        ],
        "かお" | "かおもじ" => &[
            ("(^_^)", "[顔文字]"),
            ("(*^^*)", "[顔文字]"),
            ("(´・ω・`)", "[顔文字]"),
            ("(・∀・)", "[顔文字]"),
            ("＼(^o^)／", "[顔文字]"),
            ("(>_<)", "[顔文字]"),
        ],
        "よろしく" => &[
            ("m(_ _)m", "[顔文字]"),
            ("(*・ω・)*_ _)ペコリ", "[顔文字]"),
            ("🙏", "[絵文字]"),
            ("(｀・ω・´)ゞ", "[顔文字]"),
        ],
        "おじぎ" => &[
            ("m(_ _)m", "[顔文字]"),
            ("(o_ _)o", "[顔文字]"),
            ("🙇", "[絵文字]"),
        ],
        "しょぼん" => &[
            ("(´・ω・`)", "[顔文字]"),
            ("(´･_･`)", "[顔文字]"),
            ("(´；ω；`)", "[顔文字]"),
            ("😞", "[絵文字]"),
        ],
        "まるいち" => &[("①", "[記号]"), ("❶", "[記号]")],
        "まるに" => &[("②", "[記号]"), ("❷", "[記号]")],
        "まるさん" => &[("③", "[記号]"), ("❸", "[記号]")],
        "まるよん" | "まるし" => &[("④", "[記号]"), ("❹", "[記号]")],
        "まるご" => &[("⑤", "[記号]"), ("❺", "[記号]")],
        "まるろく" => &[("⑥", "[記号]"), ("❻", "[記号]")],
        "まるなな" | "まるしち" => &[("⑦", "[記号]"), ("❼", "[記号]")],
        "まるはち" => &[("⑧", "[記号]"), ("❽", "[記号]")],
        "まるきゅう" | "まるく" => &[("⑨", "[記号]"), ("❾", "[記号]")],
        "まるじゅう" => &[("⑩", "[記号]"), ("❿", "[記号]")],
        "ぎりしゃ" => &[
            ("α", "[記号]"),
            ("β", "[記号]"),
            ("γ", "[記号]"),
            ("δ", "[記号]"),
            ("ε", "[記号]"),
            ("θ", "[記号]"),
            ("λ", "[記号]"),
            ("μ", "[記号]"),
            ("π", "[記号]"),
            ("σ", "[記号]"),
            ("φ", "[記号]"),
            ("ω", "[記号]"),
            ("Ω", "[記号]"),
        ],
        "たんい" => &[
            ("℃", "[記号]"),
            ("％", "[記号]"),
            ("㎜", "[記号]"),
            ("㎝", "[記号]"),
            ("㎞", "[記号]"),
            ("㎡", "[記号]"),
            ("㎥", "[記号]"),
            ("㎏", "[記号]"),
            ("ℓ", "[記号]"),
        ],
        "かっこ" => &[
            ("「」", "[記号]"),
            ("『』", "[記号]"),
            ("（）", "[記号]"),
            ("【】", "[記号]"),
            ("〔〕", "[記号]"),
            ("《》", "[記号]"),
            ("〈〉", "[記号]"),
            ("［］", "[記号]"),
        ],
        "おんぷ" => &[
            ("♪", "[記号]"),
            ("♫", "[記号]"),
            ("♬", "[記号]"),
            ("🎵", "[絵文字]"),
            ("🎶", "[絵文字]"),
        ],
        "てんき" => &[
            ("☀️", "[絵文字]"),
            ("☁️", "[絵文字]"),
            ("🌧️", "[絵文字]"),
            ("⛄", "[絵文字]"),
            ("⚡", "[絵文字]"),
            ("🌈", "[絵文字]"),
            ("☀", "[記号]"),
            ("☁", "[記号]"),
            ("☂", "[記号]"),
            ("☃", "[記号]"),
        ],
        "いいね" | "ぐー" => &[("👍", "[絵文字]"), ("(b^ー°)", "[顔文字]"), ("✨", "[絵文字]")],
        "ありがとう" | "かんしゃ" => &[("🙏", "[絵文字]"), ("🙇", "[絵文字]"), ("(*- -)(*_ _)ﾍﾟｺﾘ", "[顔文字]")],
        "なみだ" => &[("😢", "[絵文字]"), ("😭", "[絵文字]"), ("(T_T)", "[顔文字]")],
        "びっくり" | "びっくら" => &[("😲", "[絵文字]"), ("😱", "[絵文字]"), ("！", "[記号]"), ("Σ(ﾟДﾟ)", "[顔文字]")],
        "はてな" => &[("？", "[記号]"), ("❓", "[絵文字]"), ("🤔", "[絵文字]")],
        "ふぁいやー" => &[("🔥", "[絵文字]")],
        "めーる" => &[("✉️", "[絵文字]"), ("📧", "[絵文字]"), ("✉", "[記号]")],
        "でんわ" => &[("📞", "[絵文字]"), ("☎", "[記号]"), ("📱", "[絵文字]")],
        "とけい" => &[("🕒", "[絵文字]"), ("⏰", "[絵文字]"), ("⌛", "[絵文字]")],
        "ひらめき" | "でんきゅう" => &[("💡", "[絵文字]")],
        _ => return Vec::new(),
    };

    items
        .iter()
        .map(|&(s, a)| SpecialCandidate::new(s, a))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_time_and_wareki_are_accurate() {
        // 2026-12-25 19:20:12 UTC -> 2026-12-26 04:20:12 JST (+09:00)
        // Compute exact unix timestamp for 2026-12-25T19:20:12Z via Hinnant inverse check.
        // 2026-12-25 is day 20812 since 1970-01-01 (Friday).
        let base_day = 20_812i64;
        assert_eq!(civil_from_days(base_day), (2026, 12, 25));
        assert_eq!(weekday_ja(base_day), "金");
        let utc_secs = base_day * SECONDS_PER_DAY + 10 * 3600 + 25 * 60 + 30;

        let today = special_candidates_at_unix_secs("kyou", "きょう", utc_secs, JST_OFFSET_SECS);
        let surfaces: Vec<&str> = today.iter().map(|c| c.surface.as_str()).collect();
        assert!(surfaces.contains(&"2026年12月25日"));
        assert!(surfaces.contains(&"2026/12/25"));
        assert!(surfaces.contains(&"2026-12-25"));
        assert!(surfaces.contains(&"令和8年12月25日"));
        assert!(surfaces.contains(&"12月25日(金)"));

        let tomorrow = special_candidates_at_unix_secs("ashita", "あした", utc_secs, JST_OFFSET_SECS);
        assert!(tomorrow.iter().any(|c| c.surface == "2026年12月26日"));

        let yesterday = special_candidates_at_unix_secs("kinou", "きのう", utc_secs, JST_OFFSET_SECS);
        assert!(yesterday.iter().any(|c| c.surface == "2026年12月24日"));

        let year_next = special_candidates_at_unix_secs("rainen", "らいねん", utc_secs, JST_OFFSET_SECS);
        assert!(year_next.iter().any(|c| c.surface == "2027年"));
        assert!(year_next.iter().any(|c| c.surface == "令和9年"));

        let now = special_candidates_at_unix_secs("ima", "いま", utc_secs, JST_OFFSET_SECS);
        assert!(now.iter().any(|c| c.surface == "19:25"));
        assert!(now.iter().any(|c| c.surface == "19時25分"));
        assert!(now.iter().any(|c| c.surface == "19:25:30"));

        // Era boundaries
        assert_eq!(format_wareki_year(2019, 5, 1), Some("令和元年".to_string()));
        assert_eq!(format_wareki_year(2019, 4, 30), Some("平成31年".to_string()));
        assert_eq!(format_wareki_year(1989, 1, 8), Some("平成元年".to_string()));
        assert_eq!(format_wareki_year(1989, 1, 7), Some("昭和64年".to_string()));
        assert_eq!(format_wareki_year(1926, 12, 25), Some("昭和元年".to_string()));
    }

    #[test]
    fn calculator_handles_precedence_and_guards() {
        let c1 = eval_calc_candidates("1+2*3");
        assert_eq!(c1[0].surface, "7");
        assert_eq!(c1[0].annotation, "[計算]");

        let c2 = eval_calc_candidates("(100+25)*1.1");
        assert_eq!(c2[0].surface, "137.5");

        let c3 = eval_calc_candidates("2^10");
        assert_eq!(c3[0].surface, "1024");
        assert_eq!(c3[1].surface, "1,024");

        let c4 = eval_calc_candidates("10000/8");
        assert_eq!(c4[0].surface, "1250");
        assert_eq!(c4[1].surface, "1,250");

        let c5 = eval_calc_candidates("-(3+4)");
        assert_eq!(c5[0].surface, "-7");

        // Error guards
        assert!(eval_calc_expression("1/0").is_none());
        assert!(eval_calc_expression("1%0").is_none());
        assert!(eval_calc_expression("10^10000").is_none());
        assert!(eval_calc_expression("(1+2").is_none());
        let deep = format!("{}{}", "(".repeat(70), "1".to_string() + &")".repeat(70));
        assert!(eval_calc_expression(&deep).is_none());
    }

    #[test]
    fn unicode_postal_and_emoji_conversions() {
        let u = parse_unicode_candidate("u+3042").unwrap();
        assert_eq!(u.surface, "あ");
        assert_eq!(u.annotation, "[Unicode U+3042]");
        let u2 = parse_unicode_candidate("U+1F600").unwrap();
        assert_eq!(u2.surface, "😀");
        assert!(parse_unicode_candidate("u+ZZZZ").is_none());
        assert!(parse_unicode_candidate("u+110000").is_none());

        assert!(BUILTIN_POSTAL_CODES.len() >= 120);
        let p = lookup_postal_code("100-0001", &[]);
        assert!(p.iter().any(|c| c.surface == "東京都千代田区千代田"));
        assert!(p.iter().any(|c| c.surface == "〒100-0001"));

        let extra = parse_postal_tsv("# custom\n999-9999\t架空県架空市\n");
        let p2 = lookup_postal_code("999-9999", &extra);
        assert!(p2.iter().any(|c| c.surface == "架空県架空市"));

        let emoji = special_candidates("ha-to", "はーと", JST_OFFSET_SECS);
        assert!(emoji.iter().any(|c| c.surface == "❤️"));
        let maru = special_candidates("maruichi", "まるいち", JST_OFFSET_SECS);
        assert!(maru.iter().any(|c| c.surface == "①"));
        let kaomoji = special_candidates("shobon", "しょぼん", JST_OFFSET_SECS);
        assert!(kaomoji.iter().any(|c| c.surface == "(´・ω・`)"));
    }

    #[test]
    fn posix_tz_parser_inverts_sign_correctly() {
        assert_eq!(parse_simple_posix_tz_offset("JST-9"), Some(9 * 3600));
        assert_eq!(parse_simple_posix_tz_offset("UTC0"), Some(0));
        assert_eq!(parse_simple_posix_tz_offset("EST5"), Some(-5 * 3600));
        assert_eq!(parse_simple_posix_tz_offset("IST-5:30"), Some(5 * 3600 + 1800));
    }
}
