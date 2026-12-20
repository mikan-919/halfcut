//! 5-gate verification suite (V1..V5) for Halfcut.

use halfcut_dfa::{
    SubwordCutter, TOK_COMMIT, TOK_IN, TOK_OUT, UTF8_DFA, encode_ime_clause, target_loss_mask,
};
use halfcut_engine::{ConvertOptions, HalfcutEngine};
use halfcut_format::HcptBundle;
use halfcut_ime::{ImeOutcome, ImePhase, ImeSession, KeyInput};

#[derive(Clone, Debug)]
pub struct GateResult {
    pub id: &'static str,
    pub name: &'static str,
    pub passed: bool,
    pub detail: String,
}

/// Runs all 5 verification gates against the provided engine.
pub fn run_all_gates(engine: &HalfcutEngine) -> Vec<GateResult> {
    vec![
        gate_v1_utf8_dfa(),
        gate_v2_subword_causality(),
        gate_v3_hcpt_integrity(engine),
        gate_v4_snapshot_and_o1_state(engine),
        gate_v5_zbt_and_ime_lifecycle(engine),
    ]
}

fn is_valid_utf8_via_dfa(bytes: &[u8]) -> bool {
    let mut state = 0u8;
    for &b in bytes {
        match UTF8_DFA.step_strict(state, b) {
            Some(next) => state = next,
            None => return false,
        }
    }
    state == 0
}

/// V1: `Utf8Dfa` exhaustive `8 x 256` transition & `allowed_output_mask` soundness.
fn gate_v1_utf8_dfa() -> GateResult {
    let mut valid_transitions = 0usize;
    let mut failures = Vec::new();

    for state in 0u8..8 {
        let mask_no_commit = UTF8_DFA.allowed_output_mask(state, false);
        let mask_commit = UTF8_DFA.allowed_output_mask(state, true);
        for byte in 0u16..=255 {
            let b = byte as u8;
            let step_strict = UTF8_DFA.step_strict(state, b);

            if step_strict.is_ok_or_some() {
                if let Some(next_state) = step_strict {
                    if next_state >= 8 {
                        failures.push(format!("out-of-range next state {next_state}"));
                        break;
                    }
                    valid_transitions += 1;
                }
            }

            if mask_no_commit[byte as usize] && step_strict.is_none() {
                failures.push(format!(
                    "mask allowed invalid byte at state={state} byte=0x{b:02x}"
                ));
                break;
            }
            if mask_commit[byte as usize] && step_strict.is_none() {
                failures.push(format!(
                    "commit mask allowed invalid byte at state={state} byte=0x{b:02x}"
                ));
                break;
            }
            if state != 0 && mask_no_commit[byte as usize] != step_strict.is_some() {
                failures.push(format!(
                    "continuation mask mismatch at state={state} byte=0x{b:02x}"
                ));
                break;
            }
        }
    }

    if !is_valid_utf8_via_dfa("日本語Halfcut".as_bytes()) {
        failures.push("rejected valid UTF-8".to_string());
    }
    if is_valid_utf8_via_dfa(&[0xc0, 0xaf]) || is_valid_utf8_via_dfa(&[0xed, 0xa0, 0x80]) {
        failures.push("accepted invalid UTF-8".to_string());
    }

    GateResult {
        id: "V1",
        name: "Utf8Dfa exhaustive 8x256 & mask soundness",
        passed: failures.is_empty(),
        detail: if failures.is_empty() {
            format!("2048/2048 transitions consistent ({valid_transitions} valid)")
        } else {
            failures.join("; ")
        },
    }
}

trait OptionExt {
    fn is_ok_or_some(&self) -> bool;
}
impl<T> OptionExt for Option<T> {
    fn is_ok_or_some(&self) -> bool {
        self.is_some()
    }
}

/// V2: `SubwordCutter` streaming vs batch prefix causality + clause token framing.
fn gate_v2_subword_causality() -> GateResult {
    let inputs: &[&[u8]] = &[
        b"konnichiwa sekai",
        "日本語テストです".as_bytes(),
        b"a b c d e f",
        b"",
    ];

    for input in inputs {
        let batch = SubwordCutter::segment_bytes(input);
        let mut cutter = SubwordCutter::new();
        let mut stream = Vec::new();
        let mut cur_start = 0usize;
        for &b in *input {
            if let Some(len) = cutter.push_byte(b) {
                stream.push((cur_start, len));
                cur_start += len;
            }
        }
        if let Some(len) = cutter.flush_tail() {
            stream.push((cur_start, len));
            cur_start += len;
        }

        if stream != batch || cur_start != input.len() {
            return GateResult {
                id: "V2",
                name: "SubwordCutter streaming vs batch causality",
                passed: false,
                detail: format!("stream/batch mismatch for {} bytes", input.len()),
            };
        }

        let mut joined = Vec::with_capacity(input.len());
        for (start, len) in stream {
            joined.extend_from_slice(&input[start..start + len]);
        }
        if joined.as_slice() != *input {
            return GateResult {
                id: "V2",
                name: "SubwordCutter streaming vs batch causality",
                passed: false,
                detail: "segmented bytes do not reconstruct input".to_string(),
            };
        }
    }

    let mut clause = Vec::new();
    encode_ime_clause(b"nihon", "日本".as_bytes(), &mut clause);
    let mask = target_loss_mask(&clause);
    let framing_ok = clause.first() == Some(&TOK_IN)
        && clause.contains(&TOK_OUT)
        && clause.last() == Some(&TOK_COMMIT)
        && mask.len() == clause.len()
        && mask.iter().any(|&m| m > 0.0)
        && mask[0] == 0.0;

    GateResult {
        id: "V2",
        name: "SubwordCutter streaming vs batch causality",
        passed: framing_ok,
        detail: if framing_ok {
            "4 corpus cases lossless & causal; clause mask valid".to_string()
        } else {
            "encode_ime_clause/target_loss_mask invariant failed".to_string()
        },
    }
}

/// V3: `.hcpt` encode/decode bit-integrity & checksum tamper rejection.
fn gate_v3_hcpt_integrity(engine: &HalfcutEngine) -> GateResult {
    let bundle = engine.to_hcpt();
    let encoded = match bundle.encode() {
        Ok(b) => b,
        Err(e) => {
            return GateResult {
                id: "V3",
                name: ".hcpt bit-integrity & tamper rejection",
                passed: false,
                detail: format!("encode failed: {e}"),
            };
        }
    };

    let decoded = match HcptBundle::decode(&encoded) {
        Ok(b) => b,
        Err(e) => {
            return GateResult {
                id: "V3",
                name: ".hcpt bit-integrity & tamper rejection",
                passed: false,
                detail: format!("decode failed: {e}"),
            };
        }
    };

    let reencoded = match decoded.encode() {
        Ok(b) => b,
        Err(e) => {
            return GateResult {
                id: "V3",
                name: ".hcpt bit-integrity & tamper rejection",
                passed: false,
                detail: format!("re-encode failed: {e}"),
            };
        }
    };
    if reencoded != encoded {
        return GateResult {
            id: "V3",
            name: ".hcpt bit-integrity & tamper rejection",
            passed: false,
            detail: "re-encoded bytes differ from original".to_string(),
        };
    }

    let mut tampered = encoded.clone();
    let flip_idx = tampered.len() / 2;
    tampered[flip_idx] ^= 0x01;
    let tamper_rejected = HcptBundle::decode(&tampered).is_err();

    GateResult {
        id: "V3",
        name: ".hcpt bit-integrity & tamper rejection",
        passed: tamper_rejected,
        detail: if tamper_rejected {
            format!("{} bytes bit-exact; 1-bit flip rejected", encoded.len())
        } else {
            "tampered .hcpt payload was accepted".to_string()
        },
    }
}

/// V4: `HalfcutEngine` snapshot/restore rewind invariance & constant O(1) `state_bytes`.
fn gate_v4_snapshot_and_o1_state(base: &HalfcutEngine) -> GateResult {
    let mut eng = base.clone();
    let opts = ConvertOptions::default();

    let baseline_bytes = eng.stats().state_bytes;
    let snap = eng.snapshot();
    let before = eng.convert_preedit(b"toukyou", &opts);

    for i in 0..8 {
        let key = format!("clause{i}");
        let val = format!("文節{i}");
        eng.commit_clause(key.as_bytes(), &val);
    }

    let after_commits_bytes = eng.stats().state_bytes;
    eng.restore(&snap);
    let after_restore = eng.convert_preedit(b"toukyou", &opts);
    let after_restore_bytes = eng.stats().state_bytes;

    let o1_ok = baseline_bytes == after_commits_bytes && baseline_bytes == after_restore_bytes;
    let rewind_ok = before == after_restore;

    GateResult {
        id: "V4",
        name: "Snapshot/restore invariance & O(1) state_bytes",
        passed: o1_ok && rewind_ok,
        detail: if o1_ok && rewind_ok {
            format!("state_bytes constant at {baseline_bytes} B; rewind matched")
        } else {
            format!(
                "o1_ok={o1_ok} (base={baseline_bytes}, after={after_commits_bytes}, restored={after_restore_bytes}), rewind_ok={rewind_ok}"
            )
        },
    }
}

/// V5: ZBT online adaptation gain + `ImeSession` lifecycle.
fn gate_v5_zbt_and_ime_lifecycle(base: &HalfcutEngine) -> GateResult {
    let mut eng = base.clone();
    let opts = ConvertOptions::default();

    let raw = b"halfcut";
    let target = "ハーフカット";

    let pre_lp = eng.score_sequence(raw, target);
    eng.commit_clause(raw, target);
    let post_lp = eng.score_sequence(raw, target);
    let post = eng.convert_preedit(raw, &opts);
    let post_top = post.first().map(|c| c.text.as_str()).unwrap_or("");
    let post_score = post
        .iter()
        .find(|c| c.text == target)
        .map(|c| c.score)
        .unwrap_or(f32::NEG_INFINITY);

    let adaptation_ok = post_top == target && post_lp > pre_lp;

    let mut session = ImeSession::new(base.clone());
    let mut lifecycle_ok = session.view().phase == ImePhase::Idle;
    lifecycle_ok &= matches!(
        session.handle_key(KeyInput::Char('k')),
        ImeOutcome::Updated(ref v) if v.phase == ImePhase::Composing
    );
    lifecycle_ok &= matches!(
        session.handle_key(KeyInput::Char('a')),
        ImeOutcome::Updated(ref v) if v.raw_preedit == "ka"
    );
    lifecycle_ok &= matches!(
        session.handle_key(KeyInput::Space),
        ImeOutcome::Updated(ref v) if v.phase == ImePhase::Selecting
    );
    lifecycle_ok &= matches!(
        session.handle_key(KeyInput::Enter),
        ImeOutcome::Committed { ref view, .. } if view.phase == ImePhase::Idle
    );
    let _ = session.handle_key(KeyInput::Char('z'));
    lifecycle_ok &= matches!(
        session.handle_key(KeyInput::Escape),
        ImeOutcome::Cancelled(ref v) if v.phase == ImePhase::Idle && v.raw_preedit.is_empty()
    );
    session.reset_all();
    lifecycle_ok &= session.view().phase == ImePhase::Idle;

    GateResult {
        id: "V5",
        name: "ZBT online adaptation & ImeSession lifecycle",
        passed: adaptation_ok && lifecycle_ok,
        detail: if adaptation_ok && lifecycle_ok {
            format!(
                "target promoted to top-1 (lp {pre_lp:.2} -> {post_lp:.2}, score={post_score:.2}); lifecycle ok"
            )
        } else {
            format!("adaptation_ok={adaptation_ok} (top={post_top}), lifecycle_ok={lifecycle_ok}")
        },
    }
}
