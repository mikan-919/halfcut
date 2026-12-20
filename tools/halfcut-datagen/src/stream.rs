#![forbid(unsafe_code)]

//! Binary `.hcstream` framing, validation, and inspection utilities.
//!
//! Record wire format (SPEC.md §2):
//!   `<IN>` (`0x1C`) `{input_ascii}` `<OUT>` (`0x1D`) `{target_utf8}` `<COMMIT>` (`0x1E`)

use crate::splitter::{TOK_ALT, TOK_COMMIT, TOK_IN, TOK_OUT};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamRecord {
    pub input: String,
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamValidationError {
    pub offset: usize,
    pub message: String,
}

impl std::fmt::Display for StreamValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stream error at byte {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for StreamValidationError {}

/// Encodes a single `(input, target_utf8)` training pair into `out`.
///
/// Any accidental control bytes (`0x1C..=0x1F`) inside `input` or `target_utf8`
/// are stripped so the framed record is always structurally valid.
pub fn write_record(out: &mut Vec<u8>, input: &str, target_utf8: &str) {
    out.push(TOK_IN);
    for &b in input.as_bytes() {
        if !(TOK_IN..=TOK_ALT).contains(&b) {
            out.push(b);
        }
    }
    out.push(TOK_OUT);
    for &b in target_utf8.as_bytes() {
        if !(TOK_IN..=TOK_ALT).contains(&b) {
            out.push(b);
        }
    }
    out.push(TOK_COMMIT);
}

/// Validates an entire binary `.hcstream` buffer:
/// - Every record starts with `TOK_IN` (`0x1C`), transitions via `TOK_OUT` (`0x1D`),
///   and terminates with `TOK_COMMIT` (`0x1E`).
/// - No stray `TOK_IN`/`TOK_OUT`/`TOK_COMMIT`/`TOK_ALT` bytes occur out of place.
/// - Both `{input}` and `{target_utf8}` slices are valid UTF-8.
///
/// Returns the number of valid records on success.
pub fn validate_stream(bytes: &[u8]) -> Result<usize, StreamValidationError> {
    let mut i = 0;
    let mut count = 0;

    while i < bytes.len() {
        if bytes[i] != TOK_IN {
            return Err(StreamValidationError {
                offset: i,
                message: format!("expected TOK_IN (0x1C), found 0x{:02X}", bytes[i]),
            });
        }
        i += 1;

        let in_start = i;
        while i < bytes.len() && bytes[i] != TOK_OUT {
            if bytes[i] == TOK_IN || bytes[i] == TOK_COMMIT || bytes[i] == TOK_ALT {
                return Err(StreamValidationError {
                    offset: i,
                    message: format!(
                        "unexpected control byte 0x{:02X} inside <IN> span",
                        bytes[i]
                    ),
                });
            }
            i += 1;
        }
        if i >= bytes.len() {
            return Err(StreamValidationError {
                offset: i,
                message: "unexpected EOF before TOK_OUT (0x1D)".to_string(),
            });
        }
        if std::str::from_utf8(&bytes[in_start..i]).is_err() {
            return Err(StreamValidationError {
                offset: in_start,
                message: "invalid UTF-8 inside <IN> span".to_string(),
            });
        }
        i += 1; // skip TOK_OUT

        let out_start = i;
        while i < bytes.len() && bytes[i] != TOK_COMMIT {
            if bytes[i] == TOK_IN || bytes[i] == TOK_OUT || bytes[i] == TOK_ALT {
                return Err(StreamValidationError {
                    offset: i,
                    message: format!(
                        "unexpected control byte 0x{:02X} inside <OUT> span",
                        bytes[i]
                    ),
                });
            }
            i += 1;
        }
        if i >= bytes.len() {
            return Err(StreamValidationError {
                offset: i,
                message: "unexpected EOF before TOK_COMMIT (0x1E)".to_string(),
            });
        }
        if std::str::from_utf8(&bytes[out_start..i]).is_err() {
            return Err(StreamValidationError {
                offset: out_start,
                message: "invalid UTF-8 inside <OUT> span".to_string(),
            });
        }
        i += 1; // skip TOK_COMMIT
        count += 1;
    }

    Ok(count)
}

/// Parses a validated binary `.hcstream` buffer into `StreamRecord` items.
pub fn parse_stream(bytes: &[u8]) -> Result<Vec<StreamRecord>, StreamValidationError> {
    let mut records = Vec::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] != TOK_IN {
            return Err(StreamValidationError {
                offset: i,
                message: format!("expected TOK_IN (0x1C), found 0x{:02X}", bytes[i]),
            });
        }
        i += 1;

        let in_start = i;
        while i < bytes.len() && bytes[i] != TOK_OUT {
            if bytes[i] == TOK_IN || bytes[i] == TOK_COMMIT || bytes[i] == TOK_ALT {
                return Err(StreamValidationError {
                    offset: i,
                    message: format!(
                        "unexpected control byte 0x{:02X} inside <IN> span",
                        bytes[i]
                    ),
                });
            }
            i += 1;
        }
        if i >= bytes.len() {
            return Err(StreamValidationError {
                offset: i,
                message: "unexpected EOF before TOK_OUT (0x1D)".to_string(),
            });
        }
        let input = std::str::from_utf8(&bytes[in_start..i])
            .map_err(|_| StreamValidationError {
                offset: in_start,
                message: "invalid UTF-8 inside <IN> span".to_string(),
            })?
            .to_string();
        i += 1;

        let out_start = i;
        while i < bytes.len() && bytes[i] != TOK_COMMIT {
            if bytes[i] == TOK_IN || bytes[i] == TOK_OUT || bytes[i] == TOK_ALT {
                return Err(StreamValidationError {
                    offset: i,
                    message: format!(
                        "unexpected control byte 0x{:02X} inside <OUT> span",
                        bytes[i]
                    ),
                });
            }
            i += 1;
        }
        if i >= bytes.len() {
            return Err(StreamValidationError {
                offset: i,
                message: "unexpected EOF before TOK_COMMIT (0x1E)".to_string(),
            });
        }
        let output = std::str::from_utf8(&bytes[out_start..i])
            .map_err(|_| StreamValidationError {
                offset: out_start,
                message: "invalid UTF-8 inside <OUT> span".to_string(),
            })?
            .to_string();
        i += 1;

        records.push(StreamRecord { input, output });
    }

    Ok(records)
}

/// Pretty-prints up to `limit` records from a binary stream (all if `limit` is `None`).
pub fn format_inspect(bytes: &[u8], limit: Option<usize>) -> Result<String, StreamValidationError> {
    let records = parse_stream(bytes)?;
    let take_n = limit.unwrap_or(records.len()).min(records.len());
    let mut out = String::new();
    for (idx, rec) in records.iter().take(take_n).enumerate() {
        out.push_str(&format!(
            "[{}] <IN> {} <OUT> {} <COMMIT>\n",
            idx, rec.input, rec.output
        ));
    }
    Ok(out)
}
