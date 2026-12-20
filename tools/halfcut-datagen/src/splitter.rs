#![forbid(unsafe_code)]

//! Clause / Bunsetsu splitter for raw UTF-8 Japanese + English/code text.
//!
//! Splits text into clean spans (`min_chars..=max_chars`, default `1..=48`),
//! keeps inline ASCII identifiers (`snake_case`, `CamelCase`, numbers, symbols)
//! intact, and sanitizes stray protocol control bytes (`0x1C..=0x1F`).

pub const TOK_IN: u8 = 0x1C;
pub const TOK_OUT: u8 = 0x1D;
pub const TOK_COMMIT: u8 = 0x1E;
pub const TOK_ALT: u8 = 0x1F;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SplitConfig {
    pub min_chars: usize,
    pub max_chars: usize,
}

impl Default for SplitConfig {
    fn default() -> Self {
        Self {
            min_chars: 1,
            max_chars: 48,
        }
    }
}

/// Removes protocol control bytes (`0x1C..=0x1F`) and other ASCII C0 control
/// characters except `\t`, `\n`, `\r`, replacing them with nothing.
pub fn sanitize_control_bytes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        let b = c as u32;
        if (0x1C..=0x1F).contains(&b) {
            continue;
        }
        if b < 0x20 && c != '\n' && c != '\r' && c != '\t' {
            continue;
        }
        out.push(c);
    }
    out
}

/// Returns true if `c` is a strong clause/sentence boundary delimiter.
#[inline]
fn is_hard_boundary(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r'
            | '。'
            | '！'
            | '？'
            | '!'
            | '?'
            | '．'
            | '；'
            | '、'
            | '，'
            | '…'
            | '「'
            | '」'
            | '『'
            | '』'
            | '【'
            | '】'
            | '（'
            | '）'
            | '《'
            | '》'
            | '〔'
            | '〕'
    )
}

/// Returns true if `c` belongs to an inline ASCII identifier, number, or operator.
#[inline]
fn is_ascii_ident_or_code(c: char) -> bool {
    c.is_ascii_alphanumeric()
        || matches!(c, '_' | '-' | '.' | '/' | ':' | '+' | '=' | '<' | '>' | ';')
}

/// Splits a long clause safely at at most `max_chars` characters without breaking
/// inline ASCII identifiers (`snake_case`, `CamelCase`, numbers, code tokens) unless
/// a single identifier itself exceeds `max_chars`.
fn push_wrapped(span: &str, cfg: SplitConfig, out: &mut Vec<String>) {
    let trimmed = span.trim();
    if trimmed.is_empty() {
        return;
    }

    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= cfg.max_chars {
        if chars.len() >= cfg.min_chars {
            out.push(trimmed.to_string());
        }
        return;
    }

    let mut start = 0;
    while start < chars.len() {
        // Skip leading whitespace inside wrapped chunks
        while start < chars.len() && chars[start].is_whitespace() {
            start += 1;
        }
        if start >= chars.len() {
            break;
        }

        let remaining = chars.len() - start;
        if remaining <= cfg.max_chars {
            let chunk: String = chars[start..].iter().collect();
            let t = chunk.trim();
            if t.chars().count() >= cfg.min_chars {
                out.push(t.to_string());
            }
            break;
        }

        let hard_end = start + cfg.max_chars;
        // Prefer breaking at whitespace or a Japanese particle/script boundary.
        let mut break_at = None;
        for idx in (start + cfg.min_chars..=hard_end).rev() {
            let prev = chars[idx - 1];
            let curr = chars[idx];
            if prev.is_whitespace() || curr.is_whitespace() {
                break_at = Some(idx);
                break;
            }
            if matches!(
                prev,
                'は' | 'が' | 'を' | 'に' | 'で' | 'と' | 'の' | 'も' | 'へ' | 'や'
            ) && !is_ascii_ident_or_code(curr)
            {
                break_at = Some(idx);
                break;
            }
        }

        // Do not slice through the middle of an ASCII identifier when possible.
        let end = match break_at {
            Some(pos) => pos,
            None => {
                let mut safe = hard_end;
                while safe > start
                    && is_ascii_ident_or_code(chars[safe - 1])
                    && is_ascii_ident_or_code(chars[safe])
                {
                    safe -= 1;
                }
                if safe <= start + cfg.min_chars {
                    hard_end
                } else {
                    safe
                }
            }
        };

        let chunk: String = chars[start..end].iter().collect();
        let t = chunk.trim();
        if t.chars().count() >= cfg.min_chars {
            out.push(t.to_string());
        }
        start = end;
    }
}

/// Splits raw UTF-8 text into sanitized clause spans within `cfg.min_chars..=cfg.max_chars`.
pub fn split_clauses(raw: &str, cfg: SplitConfig) -> Vec<String> {
    let cleaned = sanitize_control_bytes(raw);
    let mut out = Vec::new();
    let mut buf = String::new();

    for c in cleaned.chars() {
        if is_hard_boundary(c) {
            if !buf.is_empty() {
                push_wrapped(&buf, cfg, &mut out);
                buf.clear();
            }
            continue;
        }
        buf.push(c);
    }

    if !buf.is_empty() {
        push_wrapped(&buf, cfg, &mut out);
    }

    out
}
