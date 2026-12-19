#![forbid(unsafe_code)]
//! `halfcut-engine`: O(1)-memory streaming inference engine for the `Galois-03a`
//! neural Japanese IME architecture (`ByteWing` + `WordTrunk` + `GOPA` + `ARL` + `ZBT`).

mod byte_wing;
mod helpers;
mod state;
mod word_trunk;
mod zbt;

use std::path::Path;
use std::time::Instant;

use halfcut_dfa::{TOK_COMMIT, TOK_IN, TOK_OUT, UTF8_DFA};
use halfcut_format::{Galois03aArchSpec, HcptBundle, ZbtSessionDelta};
use halfcut_tensor::log_softmax;

use crate::byte_wing::ByteWing;
use crate::helpers::Rng64;
use crate::state::{ByteWingState, WordTrunkState};
use crate::word_trunk::{TrunkOutput, WordTrunk};
use crate::zbt::ZbtState;

pub use crate::state::SessionSnapshot;

#[derive(Clone, Debug)]
pub struct ConvertOptions {
    pub top_k: usize,
    pub max_output_bytes: usize,
    pub arl_tau: f32,
    pub temperature: f32,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            top_k: 4,
            max_output_bytes: 128,
            arl_tau: 0.35,
            temperature: 0.0,
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct ConversionCandidate {
    pub text: String,
    pub score: f32,
    pub mode_idx: usize,
    pub loops_used: usize,
}

#[derive(Clone, Debug)]
pub struct EngineStats {
    pub state_bytes: usize,
    pub committed_clauses: u64,
    pub zbt_updates: u64,
    pub last_latency_us: u64,
}

#[derive(Clone, Debug)]
pub struct HalfcutEngine {
    spec: Galois03aArchSpec,
    step: u64,
    val_bpb: f64,
    byte_wing: ByteWing,
    word_trunk: WordTrunk,
    zbt: ZbtState,
    bw_state: ByteWingState,
    tr_state: WordTrunkState,
    committed_clauses: u64,
    zbt_updates: u64,
    last_latency_us: u64,
}

impl HalfcutEngine {
    pub fn from_hcpt(bundle: &HcptBundle) -> Result<Self, String> {
        let byte_wing = ByteWing::from_hcpt(bundle)?;
        let word_trunk = WordTrunk::from_hcpt(bundle)?;
        let zbt = ZbtState::from_hcpt(bundle)?;
        let bw_state =
            ByteWingState::new(&bundle.spec, &byte_wing.umes_init_k, &byte_wing.umes_init_v);
        let tr_state = WordTrunkState::new(&bundle.spec, &word_trunk.z_bos_raw);

        Ok(Self {
            spec: bundle.spec.clone(),
            step: bundle.step,
            val_bpb: bundle.val_bpb,
            byte_wing,
            word_trunk,
            zbt,
            bw_state,
            tr_state,
            committed_clauses: 0,
            zbt_updates: 0,
            last_latency_us: 0,
        })
    }

    pub fn load_hcpt_file(path: &Path) -> Result<Self, String> {
        let bundle = HcptBundle::load_from_file(path).map_err(|e| e.to_string())?;
        Self::from_hcpt(&bundle)
    }

    pub fn new_random_micro(seed: u64) -> Self {
        let spec = Galois03aArchSpec::micro();
        let mut rng = Rng64::new(seed);
        let byte_wing = ByteWing::new_random(&spec, &mut rng);
        let word_trunk = WordTrunk::new_random(&spec, &mut rng);
        let zbt = ZbtState::new(&spec);
        let bw_state = ByteWingState::new(&spec, &byte_wing.umes_init_k, &byte_wing.umes_init_v);
        let tr_state = WordTrunkState::new(&spec, &word_trunk.z_bos_raw);

        Self {
            spec,
            step: 0,
            val_bpb: 0.0,
            byte_wing,
            word_trunk,
            zbt,
            bw_state,
            tr_state,
            committed_clauses: 0,
            zbt_updates: 0,
            last_latency_us: 0,
        }
    }

    pub fn to_hcpt(&self) -> HcptBundle {
        let mut tensors = Vec::new();
        self.byte_wing.save_hcpt(&mut tensors);
        self.word_trunk.save_hcpt(&mut tensors);
        self.zbt.save_hcpt(&mut tensors);
        HcptBundle {
            spec: self.spec.clone(),
            step: self.step,
            val_bpb: self.val_bpb,
            tensors,
        }
    }

    pub fn spec(&self) -> &Galois03aArchSpec {
        &self.spec
    }

    pub fn step(&self) -> u64 {
        self.step
    }

    pub fn val_bpb(&self) -> f64 {
        self.val_bpb
    }

    pub fn snapshot(&self) -> SessionSnapshot {
        SessionSnapshot {
            byte_wing: self.bw_state.clone(),
            word_trunk: self.tr_state.clone(),
            zbt: self.zbt.clone(),
            committed_clauses: self.committed_clauses,
            zbt_updates: self.zbt_updates,
        }
    }

    pub fn restore(&mut self, snap: &SessionSnapshot) {
        self.bw_state = snap.byte_wing.clone();
        self.tr_state = snap.word_trunk.clone();
        self.zbt = snap.zbt.clone();
        self.committed_clauses = snap.committed_clauses;
        self.zbt_updates = snap.zbt_updates;
    }

    pub fn reset_session(&mut self) {
        self.bw_state
            .reset(&self.byte_wing.umes_init_k, &self.byte_wing.umes_init_v);
        self.tr_state.reset(&self.word_trunk.z_bos_raw);
        self.committed_clauses = 0;
        self.last_latency_us = 0;
    }

    fn next_byte_logits(
        &self,
        bw_state: &mut ByteWingState,
        allow_commit: bool,
    ) -> (Vec<f32>, [f32; 256]) {
        let h_out = self.byte_wing.step_right_hidden(bw_state);
        let mut hi = [0.0f32; 16];
        let mut lo = [0.0f32; 256];
        self.byte_wing.split_nibble_logits(&h_out, &mut hi, &mut lo);
        self.zbt.apply_nibble_delta(&h_out, &mut hi, &mut lo);

        let mut logits = [0.0f32; 256];
        ByteWing::combine_nibbles(&hi, &lo, &mut logits);

        let mask = UTF8_DFA.allowed_output_mask(bw_state.utf8_state, allow_commit);
        let penalty = self.spec.dfa_penalty;
        for (b, l) in logits.iter_mut().enumerate() {
            if !mask[b] {
                *l -= penalty;
            }
        }
        (h_out, logits)
    }

    fn encode_preedit(
        &self,
        raw_keys: &[u8],
        bw_state: &mut ByteWingState,
        tr_state: &mut WordTrunkState,
        arl_tau: f32,
        write_trunk_state: bool,
    ) -> TrunkOutput {
        if let Some(wv) = self.byte_wing.step_left_byte(TOK_IN, bw_state) {
            let _ = self
                .word_trunk
                .forward_word(&wv, tr_state, arl_tau, write_trunk_state);
        }
        for &b in raw_keys {
            if let Some(wv) = self.byte_wing.step_left_byte(b, bw_state) {
                let _ = self
                    .word_trunk
                    .forward_word(&wv, tr_state, arl_tau, write_trunk_state);
            }
        }
        let wv_final = self.byte_wing.flush_word(bw_state);
        let mut out = self
            .word_trunk
            .forward_word(&wv_final, tr_state, arl_tau, write_trunk_state);
        let _ = self.byte_wing.step_left_byte(TOK_OUT, bw_state);
        bw_state.push_hist_byte(TOK_OUT as u16);

        self.zbt.apply_ctx_delta(&out.primary_z, &mut out.byte_ctx);
        out
    }

    pub fn score_sequence(&self, raw_keys: &[u8], target_utf8: &str) -> f32 {
        let mut bw = self.bw_state.clone();
        let mut tr = self.tr_state.clone();
        let trunk_out = self.encode_preedit(raw_keys, &mut bw, &mut tr, 0.35, false);

        bw.active_byte_ctx.copy_from_slice(&trunk_out.byte_ctx);
        bw.active_word_slots
            .copy_from_slice(&trunk_out.word_to_byte_slots);
        bw.word_byte_slot = 0;

        let mut total_lp = 0.0f32;
        let mut log_probs = [0.0f32; 256];
        let bytes = target_utf8.as_bytes();

        for &tb in bytes {
            let (_h, logits) = self.next_byte_logits(&mut bw, false);
            log_softmax(&logits, &mut log_probs);
            total_lp += log_probs[tb as usize];
            bw.utf8_state = UTF8_DFA.step(bw.utf8_state, tb);
            bw.push_hist_byte(tb as u16);
        }
        let (_h, logits) = self.next_byte_logits(&mut bw, true);
        log_softmax(&logits, &mut log_probs);
        total_lp += log_probs[TOK_COMMIT as usize];
        total_lp
    }

    pub fn convert_preedit(
        &mut self,
        raw_keys: &[u8],
        opts: &ConvertOptions,
    ) -> Vec<ConversionCandidate> {
        let t0 = Instant::now();
        let mut bw_base = self.bw_state.clone();
        let mut tr_base = self.tr_state.clone();

        let trunk_out =
            self.encode_preedit(raw_keys, &mut bw_base, &mut tr_base, opts.arl_tau, false);
        let loops_used = trunk_out.loops_used;
        let k_limit = opts.top_k.max(1);
        let max_bytes = opts.max_output_bytes.max(1);

        let mut candidates: Vec<ConversionCandidate> = Vec::new();
        let mut seen = Vec::<String>::new();

        for (ep_text, hits) in self.zbt.lookup_episodic(raw_keys) {
            if !seen.contains(&ep_text) {
                let neural_lp = self.score_sequence(raw_keys, &ep_text);
                let copy_bonus = 24.0 + (hits as f32).ln() * 2.0 + (ep_text.len() as f32) * 3.0;
                let score = (neural_lp + copy_bonus).max(-0.25);
                seen.push(ep_text.clone());
                candidates.push(ConversionCandidate {
                    text: ep_text,
                    score,
                    mode_idx: 0,
                    loops_used,
                });
            }
        }

        let mut mode_order: Vec<usize> = (0..trunk_out.modes.len()).collect();
        mode_order.sort_by(|&a, &b| {
            trunk_out.mode_probs[b]
                .partial_cmp(&trunk_out.mode_probs[a])
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let temp = if opts.temperature > 1e-4 {
            opts.temperature
        } else {
            1.0
        };

        for mode_idx in mode_order {
            let mut bw = bw_base.clone();
            let (slots, mut ctx) = self
                .word_trunk
                .project_mode_to_byte_ctx(&trunk_out.modes[mode_idx]);
            self.zbt
                .apply_ctx_delta(&trunk_out.modes[mode_idx], &mut ctx);
            bw.active_word_slots.copy_from_slice(&slots);
            bw.active_byte_ctx.copy_from_slice(&ctx);
            bw.word_byte_slot = 0;

            let mut out_bytes = Vec::<u8>::new();
            let mut score = trunk_out.mode_probs[mode_idx].max(1e-6).ln();
            let mut log_probs = [0.0f32; 256];

            for step_i in 0..max_bytes {
                let allow_commit = bw.utf8_state == 0 && step_i > 0;
                let (_h, mut logits) = self.next_byte_logits(&mut bw, allow_commit);
                if (temp - 1.0).abs() > 1e-4 {
                    for l in &mut logits {
                        *l /= temp;
                    }
                }
                log_softmax(&logits, &mut log_probs);

                let mask = UTF8_DFA.allowed_output_mask(bw.utf8_state, allow_commit);
                let mut best_b: Option<u8> = None;
                let mut best_lp = f32::NEG_INFINITY;
                for (b, &allowed) in mask.iter().enumerate() {
                    if allowed && log_probs[b] > best_lp {
                        best_lp = log_probs[b];
                        best_b = Some(b as u8);
                    }
                }

                let Some(b) = best_b else {
                    break;
                };
                if b == TOK_COMMIT {
                    score += best_lp;
                    break;
                }

                let Some(next_state) = UTF8_DFA.step_strict(bw.utf8_state, b) else {
                    break;
                };
                bw.utf8_state = next_state;
                bw.push_hist_byte(b as u16);
                out_bytes.push(b);
                score += best_lp;
            }

            let text = match String::from_utf8(out_bytes) {
                Ok(s) => s,
                Err(e) => {
                    let valid_up_to = e.utf8_error().valid_up_to();
                    String::from_utf8(e.into_bytes()[..valid_up_to].to_vec()).unwrap_or_default()
                }
            };

            if !seen.contains(&text) {
                seen.push(text.clone());
                candidates.push(ConversionCandidate {
                    text,
                    score,
                    mode_idx,
                    loops_used,
                });
            }
            if candidates.len() >= k_limit {
                break;
            }
        }

        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        candidates.truncate(k_limit);
        self.last_latency_us = t0.elapsed().as_micros() as u64;
        candidates
    }

    pub fn commit_clause(&mut self, raw_keys: &[u8], chosen_utf8: &str) -> EngineStats {
        let t0 = Instant::now();
        let mut bw = self.bw_state.clone();
        let mut tr = self.tr_state.clone();

        let trunk_out = self.encode_preedit(raw_keys, &mut bw, &mut tr, 0.35, true);

        bw.active_byte_ctx.copy_from_slice(&trunk_out.byte_ctx);
        bw.active_word_slots
            .copy_from_slice(&trunk_out.word_to_byte_slots);
        bw.word_byte_slot = 0;

        let chosen_bytes = chosen_utf8.as_bytes();
        let mut hidden_states = Vec::with_capacity(chosen_bytes.len() + 1);
        let mut targets = Vec::with_capacity(chosen_bytes.len() + 1);

        for &b in chosen_bytes {
            let h = self.byte_wing.step_right_hidden(&mut bw);
            hidden_states.push(h);
            targets.push(b);

            bw.utf8_state = UTF8_DFA.step(bw.utf8_state, b);
            bw.push_hist_byte(b as u16);

            if let Some(wv) = self.byte_wing.step_left_byte(b, &mut bw) {
                let _ = self.word_trunk.forward_word(&wv, &mut tr, 0.35, true);
            }
        }

        let h_commit = self.byte_wing.step_right_hidden(&mut bw);
        hidden_states.push(h_commit);
        targets.push(TOK_COMMIT);
        let _ = self.byte_wing.step_left_byte(TOK_COMMIT, &mut bw);
        bw.utf8_state = 0;
        bw.push_hist_byte(TOK_COMMIT as u16);

        self.zbt.update_on_commit(
            raw_keys,
            chosen_utf8,
            &trunk_out.primary_z,
            &hidden_states,
            &targets,
            0.35,
        );

        self.bw_state = bw;
        self.tr_state = tr;
        self.committed_clauses += 1;
        self.zbt_updates += 1;
        self.last_latency_us = t0.elapsed().as_micros() as u64;
        self.stats()
    }

    pub fn export_zbt_delta(&self) -> ZbtSessionDelta {
        self.zbt.export_delta()
    }

    pub fn import_zbt_delta(&mut self, delta: &ZbtSessionDelta) -> Result<(), String> {
        self.zbt.import_delta(delta)
    }

    pub fn stats(&self) -> EngineStats {
        EngineStats {
            state_bytes: self.bw_state.byte_size()
                + self.tr_state.byte_size()
                + self.zbt.byte_size(),
            committed_clauses: self.committed_clauses,
            zbt_updates: self.zbt_updates,
            last_latency_us: self.last_latency_us,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hcpt_roundtrip_exact_equivalence() {
        let mut engine = HalfcutEngine::new_random_micro(42);
        let bundle = engine.to_hcpt();
        let mut reloaded = HalfcutEngine::from_hcpt(&bundle).expect("from_hcpt should succeed");

        let opts = ConvertOptions {
            top_k: 4,
            max_output_bytes: 24,
            arl_tau: 0.35,
            temperature: 0.0,
        };
        assert_eq!(
            engine.convert_preedit(b"knt", &opts),
            reloaded.convert_preedit(b"knt", &opts)
        );
        let lp1 = engine.score_sequence(b"knt", "hello");
        let lp2 = reloaded.score_sequence(b"knt", "hello");
        assert!((lp1 - lp2).abs() < 1e-6);
    }

    #[test]
    fn snapshot_restore_and_zero_drift() {
        let mut engine = HalfcutEngine::new_random_micro(7);
        let opts = ConvertOptions::default();
        let snap = engine.snapshot();
        let _ = engine.convert_preedit(b"knt", &opts);
        let _ = engine.convert_preedit(b"kntx", &opts);
        let c_after_edits = engine.convert_preedit(b"kntw", &opts);

        let mut fresh = HalfcutEngine::new_random_micro(7);
        fresh.restore(&snap);
        assert_eq!(c_after_edits, fresh.convert_preedit(b"kntw", &opts));
    }

    #[test]
    fn constant_o1_state_bytes_across_50_commits() {
        let mut engine = HalfcutEngine::new_random_micro(99);
        let initial_bytes = engine.stats().state_bytes;
        for i in 0..50u64 {
            let keys = format!("key{i}");
            let val = format!("文節{i}");
            let st = engine.commit_clause(keys.as_bytes(), &val);
            assert_eq!(st.state_bytes, initial_bytes);
        }
    }

    #[test]
    fn zbt_online_plasticity_boosts_committed_noun() {
        let mut engine = HalfcutEngine::new_random_micro(123);
        let jp_target = "新宿";
        let jp_keys = b"shinjuku";
        let jp_before = engine.score_sequence(jp_keys, jp_target);
        engine.commit_clause(jp_keys, jp_target);
        let jp_after = engine.score_sequence(jp_keys, jp_target);
        assert!(jp_after > jp_before);
        let cands = engine.convert_preedit(jp_keys, &ConvertOptions::default());
        assert_eq!(cands.first().map(|c| c.text.as_str()), Some(jp_target));
    }

    #[test]
    fn valid_utf8_across_noisy_ascii_inputs() {
        let mut engine = HalfcutEngine::new_random_micro(2026);
        let opts = ConvertOptions::default();
        for inp in [
            &b""[..],
            b"a",
            b"!!!@@@###$$$",
            b"qwertyuiopasdfghjklzxcvbnm",
            b"shinjuku shinagawa shibuya",
        ] {
            let cands = engine.convert_preedit(inp, &opts);
            assert!(!cands.is_empty());
            for c in &cands {
                assert!(std::str::from_utf8(c.text.as_bytes()).is_ok());
            }
        }
    }
}
