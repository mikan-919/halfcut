#![forbid(unsafe_code)]
//! `halfcut-engine`: O(1)-memory streaming inference engine for the `Galois-03a`
//! neural Japanese IME architecture (`ByteWing` + `WordTrunk` + `GOPA` + `ARL` + `ZBT`),
//! aligned 1-to-1 with the `Galois-03a` CUDA forward graph.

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
use crate::word_trunk::WordTrunk;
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

const MAX_SURROUNDING_CONTEXT_BYTES: usize = 64;
const MAX_CLAUSES_BEFORE_REPRIME: usize = 8;
const MAX_BYTES_BEFORE_REPRIME: usize = 256;

fn utf8_tail_slice(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut start = s.len() - max_bytes;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    &s[start..]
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
    last_surrounding_context: String,
    recent_committed_text: String,
    clauses_since_reprime: usize,
    bytes_since_reprime: usize,
}

impl HalfcutEngine {
    pub fn from_hcpt(bundle: &HcptBundle) -> Result<Self, String> {
        let byte_wing = ByteWing::from_hcpt(bundle)?;
        let word_trunk = WordTrunk::from_hcpt(bundle)?;
        let zbt = ZbtState::from_hcpt(bundle)?;
        let bw_state = ByteWingState::new(
            &bundle.spec,
            &byte_wing.umes_init_k,
            &byte_wing.umes_init_v,
            &byte_wing.byte_bos,
            &byte_wing.w_bos,
        );
        let tr_state = WordTrunkState::new(&bundle.spec);

        let mut eng = Self {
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
            last_surrounding_context: String::new(),
            recent_committed_text: String::new(),
            clauses_since_reprime: 0,
            bytes_since_reprime: 0,
        };
        eng.prime_initial_word();
        Ok(eng)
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
        let bw_state = ByteWingState::new(
            &spec,
            &byte_wing.umes_init_k,
            &byte_wing.umes_init_v,
            &byte_wing.byte_bos,
            &byte_wing.w_bos,
        );
        let tr_state = WordTrunkState::new(&spec);

        let mut eng = Self {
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
            last_surrounding_context: String::new(),
            recent_committed_text: String::new(),
            clauses_since_reprime: 0,
            bytes_since_reprime: 0,
        };
        eng.prime_initial_word();
        eng
    }

    /// Primes word `0` of the session using `z_prev[0] = z_bos_spherical`.
    fn prime_initial_word(&mut self) {
        let z_bos = self.word_trunk.z_bos_spherical();
        let d_byte = self.spec.d_byte as usize;
        let mut byte_ctx = vec![0.0; d_byte];
        self.word_trunk.step_z_prev(
            &z_bos,
            &mut self.tr_state,
            &mut self.bw_state.active_plan,
            &mut self.bw_state.active_word_slots,
            &mut byte_ctx,
        );
        self.zbt
            .apply_ctx_delta(&self.bw_state.active_plan.h_plan, &mut byte_ctx);
        self.byte_wing.compute_u_word_ctx(
            &byte_ctx,
            &self.bw_state.prev_w_left,
            &self.bw_state.umes,
            &mut self.bw_state.active_u_word_ctx,
        );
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
        self.last_surrounding_context.clear();
        self.recent_committed_text.clear();
        self.clauses_since_reprime = 0;
        self.bytes_since_reprime = 0;
    }

    fn reset_streaming_state(&mut self) {
        self.bw_state.reset(
            &self.byte_wing.umes_init_k,
            &self.byte_wing.umes_init_v,
            &self.byte_wing.byte_bos,
            &self.byte_wing.w_bos,
        );
        self.tr_state.reset();
        self.prime_initial_word();
        self.clauses_since_reprime = 0;
        self.bytes_since_reprime = 0;
    }

    fn prime_utf8_bytes(&mut self, tail: &str) {
        self.reset_streaming_state();
        if tail.is_empty() {
            return;
        }
        let mut bw = self.bw_state.clone();
        let mut tr = self.tr_state.clone();
        let mut count = 0usize;
        for &b in tail.as_bytes() {
            if !(TOK_IN..=0x1F).contains(&b) {
                let _ = self.observe_byte(b, &mut bw, &mut tr);
                count += 1;
            }
        }
        let _ = self.observe_byte(TOK_COMMIT, &mut bw, &mut tr);
        count += 1;
        self.bw_state = bw;
        self.tr_state = tr;
        self.bytes_since_reprime = count;
    }

    /// Primes the streaming ByteWing/WordTrunk context with preceding UTF-8 text
    /// (last 64 bytes aligned to a UTF-8 char boundary). No-op when unchanged.
    pub fn prime_surrounding_context(&mut self, surrounding_utf8: &str) {
        let tail = utf8_tail_slice(surrounding_utf8, MAX_SURROUNDING_CONTEXT_BYTES);
        if tail == self.last_surrounding_context {
            return;
        }
        let tail_owned = tail.to_string();
        self.last_surrounding_context = tail_owned.clone();
        self.recent_committed_text = tail_owned.clone();
        self.prime_utf8_bytes(&tail_owned);
    }

    /// Resets only the streaming cursor / hidden-state context while preserving ZBT learning.
    pub fn reset_stream_context(&mut self) {
        self.reset_streaming_state();
        self.last_surrounding_context.clear();
        self.recent_committed_text.clear();
    }

    /// Clears all ZBT learned state (adapters, episodic ring, suppression list)
    /// and resets the streaming context.
    pub fn reset_learning(&mut self) {
        self.zbt.clear_all();
        self.reset_stream_context();
        self.committed_clauses = 0;
        self.zbt_updates = 0;
        self.last_latency_us = 0;
    }

    pub fn reset_session(&mut self) {
        self.reset_stream_context();
        self.committed_clauses = 0;
        self.last_latency_us = 0;
    }

    /// Evaluates next-byte log-probabilities at the current cursor without mutating state.
    fn peek_next_byte_logprobs(&self, bw: &ByteWingState, out_logp256: &mut [f32; 256]) {
        let s_byte = self.byte_wing.peek_right_hidden(bw);
        self.byte_wing.nibble_dfa_logprobs256(
            &s_byte,
            bw.cutter.dfa_state,
            self.spec.dfa_penalty,
            &self.zbt,
            out_logp256,
        );
    }

    /// Observes a single byte `b`, advancing Right KV, Left encoder, 3-Tier Causal Cutter,
    /// Delayed `m' <= M - 2` `U-MES-KV`, and `WordTrunk` (when `step.word_completed` fires).
    /// Returns `s_byte[t]` at the position where `b` was observed.
    fn observe_byte(&self, b: u8, bw: &mut ByteWingState, tr: &mut WordTrunkState) -> Vec<f32> {
        let s_byte = self.byte_wing.advance_right_hidden(bw);
        self.byte_wing.step_left_only(b, bw);

        let step = bw.cutter.push_byte(b);
        bw.utf8_state = bw.cutter.dfa_state;

        if step.word_completed {
            let w_left = self.byte_wing.pack_completed_word(bw);
            self.byte_wing
                .on_word_and_macro_boundary(&w_left, step.macro_completed, &mut bw.umes);
            bw.prev_w_left.copy_from_slice(&w_left);

            let e_true = self.word_trunk.encode_word_fiber(&w_left);
            let mut byte_ctx = vec![0.0; self.spec.d_byte as usize];
            self.word_trunk.step_z_prev(
                &e_true,
                tr,
                &mut bw.active_plan,
                &mut bw.active_word_slots,
                &mut byte_ctx,
            );
            self.zbt
                .apply_ctx_delta(&bw.active_plan.h_plan, &mut byte_ctx);
            self.byte_wing.compute_u_word_ctx(
                &byte_ctx,
                &bw.prev_w_left,
                &bw.umes,
                &mut bw.active_u_word_ctx,
            );
        }

        s_byte
    }

    /// Streams `<IN>{raw_keys}<OUT>` through the exact `Galois-03a` causal graph.
    fn observe_preedit(&self, raw_keys: &[u8], bw: &mut ByteWingState, tr: &mut WordTrunkState) {
        let _ = self.observe_byte(TOK_IN, bw, tr);
        for &b in raw_keys {
            if !(TOK_IN..=0x1F).contains(&b) {
                let _ = self.observe_byte(b, bw, tr);
            }
        }
        let _ = self.observe_byte(TOK_OUT, bw, tr);
    }

    /// Applies an explicit GOPA Spin(4) mode `mode_idx` to the active open target word.
    fn apply_mode_override(&self, bw: &mut ByteWingState, mode_idx: usize) {
        let mut byte_ctx = vec![0.0; self.spec.d_byte as usize];
        let h_plan = self.word_trunk.project_plan_mode(
            &bw.active_plan,
            mode_idx,
            &mut bw.active_word_slots,
            &mut byte_ctx,
        );
        self.zbt.apply_ctx_delta(&h_plan, &mut byte_ctx);
        self.byte_wing.compute_u_word_ctx(
            &byte_ctx,
            &bw.prev_w_left,
            &bw.umes,
            &mut bw.active_u_word_ctx,
        );
    }

    /// Greedy autoregressive decode from `(bw, tr)` under RFC-3629 `UTF8_DFA`,
    /// optionally forcing `forced_first_byte` at `step_i == 0`.
    #[allow(clippy::too_many_arguments)]
    fn decode_branch(
        &self,
        mut bw: ByteWingState,
        mut tr: WordTrunkState,
        max_bytes: usize,
        temp: f32,
        allow_empty: bool,
        prior_score: f32,
        forced_first_byte: Option<(u8, f32)>,
    ) -> (String, f32) {
        let mut out_bytes = Vec::<u8>::new();
        let mut score = prior_score;
        let mut out_dfa: u8 = 0;
        let mut log_probs = [0.0f32; 256];
        let mut scaled = [0.0f32; 256];

        for step_i in 0..max_bytes {
            let allow_commit = out_dfa == 0 && (step_i > 0 || allow_empty);
            let chosen = if step_i == 0
                && let Some((fb, flp)) = forced_first_byte
            {
                Some((fb, flp))
            } else {
                self.peek_next_byte_logprobs(&bw, &mut log_probs);
                if (temp - 1.0).abs() > 1e-4 {
                    for i in 0..256 {
                        scaled[i] = log_probs[i] / temp;
                    }
                    log_softmax(&scaled, &mut log_probs);
                }
                let mask = UTF8_DFA.allowed_output_mask(out_dfa, allow_commit);
                let mut best_b: Option<u8> = None;
                let mut best_lp = f32::NEG_INFINITY;
                for (b, &allowed) in mask.iter().enumerate() {
                    if allowed && log_probs[b] > best_lp {
                        best_lp = log_probs[b];
                        best_b = Some(b as u8);
                    }
                }
                best_b.map(|b| (b, best_lp))
            };

            let Some((b, lp)) = chosen else {
                break;
            };
            if b == TOK_COMMIT {
                score += lp;
                break;
            }
            let Some(next_dfa) = UTF8_DFA.step_strict(out_dfa, b) else {
                break;
            };
            out_dfa = next_dfa;
            out_bytes.push(b);
            score += lp;
            let _ = self.observe_byte(b, &mut bw, &mut tr);
        }

        let text = match String::from_utf8(out_bytes) {
            Ok(s) => s,
            Err(e) => {
                let valid_up_to = e.utf8_error().valid_up_to();
                String::from_utf8(e.into_bytes()[..valid_up_to].to_vec()).unwrap_or_default()
            }
        };
        (text, score)
    }

    pub fn score_sequence(&self, raw_keys: &[u8], target_utf8: &str) -> f32 {
        let mut bw = self.bw_state.clone();
        let mut tr = self.tr_state.clone();
        self.observe_preedit(raw_keys, &mut bw, &mut tr);

        let mut total_lp = 0.0f32;
        let mut log_probs = [0.0f32; 256];
        for &tb in target_utf8.as_bytes() {
            self.peek_next_byte_logprobs(&bw, &mut log_probs);
            total_lp += log_probs[tb as usize];
            let _ = self.observe_byte(tb, &mut bw, &mut tr);
        }
        self.peek_next_byte_logprobs(&bw, &mut log_probs);
        total_lp += log_probs[TOK_COMMIT as usize];

        let hits = self.zbt.episodic_hits(raw_keys, target_utf8);
        if hits > 0 {
            total_lp += 4.0 + (hits as f32).ln() * 2.0;
        }
        total_lp
    }

    /// Looks up exact user-committed ZBT episodic entries for `raw_keys` in O(r_fast).
    pub fn lookup_episodic(&self, raw_keys: &[u8]) -> Vec<(String, u32)> {
        self.zbt.lookup_episodic(raw_keys)
    }

    /// Looks up learned episodic `(raw_key, value)` entries whose key starts with `raw_prefix`,
    /// ordered by hit count then recency, excluding suppressed pairs.
    pub fn lookup_episodic_prefix(
        &self,
        raw_prefix: &[u8],
        max_results: usize,
    ) -> Vec<(String, String)> {
        self.zbt.lookup_episodic_prefix(raw_prefix, max_results)
    }

    /// Deletes matching learned entries from episodic memory and adds them to the suppression list.
    pub fn forget_learned(&mut self, raw_keys: &[u8], surface: &str) -> bool {
        self.zbt.forget_entry(raw_keys, surface)
    }

    /// Scores multiple candidate UTF-8 targets sharing the same `raw_keys` input prefix,
    /// running `observe_preedit(raw_keys)` only once across the batch.
    pub fn score_candidates_shared_prefix(&self, raw_keys: &[u8], targets: &[String]) -> Vec<f32> {
        if targets.is_empty() {
            return Vec::new();
        }
        let mut bw_base = self.bw_state.clone();
        let mut tr_base = self.tr_state.clone();
        self.observe_preedit(raw_keys, &mut bw_base, &mut tr_base);

        let mut scores = Vec::with_capacity(targets.len());
        let mut log_probs = [0.0f32; 256];
        for target_utf8 in targets {
            let mut bw = bw_base.clone();
            let mut tr = tr_base.clone();
            let mut total_lp = 0.0f32;
            for &tb in target_utf8.as_bytes() {
                self.peek_next_byte_logprobs(&bw, &mut log_probs);
                total_lp += log_probs[tb as usize];
                let _ = self.observe_byte(tb, &mut bw, &mut tr);
            }
            self.peek_next_byte_logprobs(&bw, &mut log_probs);
            total_lp += log_probs[TOK_COMMIT as usize];

            let hits = self.zbt.episodic_hits(raw_keys, target_utf8);
            if hits > 0 {
                total_lp += 4.0 + (hits as f32).ln() * 2.0;
            }
            scores.push(total_lp);
        }
        scores
    }

    pub fn convert_preedit(
        &mut self,
        raw_keys: &[u8],
        opts: &ConvertOptions,
    ) -> Vec<ConversionCandidate> {
        let t0 = Instant::now();
        let mut bw_base = self.bw_state.clone();
        let mut tr_base = self.tr_state.clone();
        self.observe_preedit(raw_keys, &mut bw_base, &mut tr_base);

        let loops_used = bw_base.active_plan.loops_used;
        let k_star = bw_base.active_plan.k_star;
        let k_hyp = bw_base.active_plan.modes.len();
        let k_limit = opts.top_k.max(1);
        let max_bytes = raw_keys
            .len()
            .saturating_mul(3)
            .saturating_add(12)
            .clamp(12, opts.max_output_bytes.max(1));
        let allow_empty = raw_keys.is_empty();
        let temp = if opts.temperature > 1e-4 {
            opts.temperature
        } else {
            1.0
        };

        let mut candidates: Vec<ConversionCandidate> = Vec::new();
        let mut seen = Vec::<String>::new();

        // 1. ZBT Clock-1 Episodic Fast Memory candidates
        for (ep_text, hits) in self.zbt.lookup_episodic(raw_keys) {
            if !seen.contains(&ep_text) {
                let neural_lp = self.score_sequence(raw_keys, &ep_text);
                let copy_bonus = 24.0 + (hits as f32).ln() * 2.0 + (ep_text.len() as f32) * 3.0;
                let score = (neural_lp + copy_bonus).max(-0.25);
                seen.push(ep_text.clone());
                candidates.push(ConversionCandidate {
                    text: ep_text,
                    score,
                    mode_idx: k_star,
                    loops_used,
                });
            }
        }

        // 2. Primary Hard 1-Hot Mode (`k_star` — exact 1:1 parity with GPU `Galois03aModel::convert_ime`)
        let (primary_text, primary_score) = self.decode_branch(
            bw_base.clone(),
            tr_base.clone(),
            max_bytes,
            temp,
            allow_empty,
            0.0,
            None,
        );
        if !seen.contains(&primary_text) {
            seen.push(primary_text.clone());
            candidates.push(ConversionCandidate {
                text: primary_text,
                score: primary_score,
                mode_idx: k_star,
                loops_used,
            });
        }

        // 3. Alternative GOPA Spin(4) Multi-Mode hypotheses (`mode_idx != k_star`), ordered by `mode_probs`
        if candidates.len() < k_limit && k_hyp > 1 {
            let p_star = bw_base.active_plan.mode_probs[k_star].max(1e-6);
            let mut alt_modes: Vec<usize> = (0..k_hyp).filter(|&m| m != k_star).collect();
            alt_modes.sort_by(|&a, &b| {
                bw_base.active_plan.mode_probs[b]
                    .partial_cmp(&bw_base.active_plan.mode_probs[a])
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

            for mode_idx in alt_modes {
                let mut bw_alt = bw_base.clone();
                self.apply_mode_override(&mut bw_alt, mode_idx);
                let rel_prior =
                    (bw_base.active_plan.mode_probs[mode_idx].max(1e-6) / p_star).ln() - 0.05;
                let (text, score) = self.decode_branch(
                    bw_alt,
                    tr_base.clone(),
                    max_bytes,
                    temp,
                    allow_empty,
                    rel_prior,
                    None,
                );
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
        }

        // 4. First-byte beam diversity fallback if `top_k` asks for additional distinct candidates
        if candidates.len() < k_limit {
            let mut lp0 = [0.0f32; 256];
            self.peek_next_byte_logprobs(&bw_base, &mut lp0);
            let mask0 = UTF8_DFA.allowed_output_mask(0, allow_empty);
            let mut ranked_b0: Vec<(u8, f32)> = (0..256usize)
                .filter(|&b| mask0[b] && b != TOK_COMMIT as usize)
                .map(|b| (b as u8, lp0[b]))
                .collect();
            ranked_b0.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

            for (fb, flp) in ranked_b0.into_iter().skip(1).take(k_limit * 2) {
                let (text, score) = self.decode_branch(
                    bw_base.clone(),
                    tr_base.clone(),
                    max_bytes,
                    temp,
                    allow_empty,
                    -0.05,
                    Some((fb, flp)),
                );
                if !seen.contains(&text) {
                    seen.push(text.clone());
                    candidates.push(ConversionCandidate {
                        text,
                        score,
                        mode_idx: k_star,
                        loops_used,
                    });
                }
                if candidates.len() >= k_limit {
                    break;
                }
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
        self.commit_clause_with_options(raw_keys, chosen_utf8, true)
    }

    pub fn commit_clause_with_options(
        &mut self,
        raw_keys: &[u8],
        chosen_utf8: &str,
        learn_zbt: bool,
    ) -> EngineStats {
        let t0 = Instant::now();
        let mut bw = self.bw_state.clone();
        let mut tr = self.tr_state.clone();

        self.observe_preedit(raw_keys, &mut bw, &mut tr);
        let z_trunk_for_zbt = if learn_zbt {
            bw.active_plan.h_plan.clone()
        } else {
            Vec::new()
        };

        let chosen_bytes = chosen_utf8.as_bytes();
        let mut hidden_states = if learn_zbt {
            Vec::with_capacity(chosen_bytes.len() + 1)
        } else {
            Vec::new()
        };
        let mut targets = if learn_zbt {
            Vec::with_capacity(chosen_bytes.len() + 1)
        } else {
            Vec::new()
        };

        for &b in chosen_bytes {
            let s_byte = self.observe_byte(b, &mut bw, &mut tr);
            if learn_zbt {
                hidden_states.push(s_byte);
                targets.push(b);
            }
        }
        let s_commit = self.observe_byte(TOK_COMMIT, &mut bw, &mut tr);
        if learn_zbt {
            hidden_states.push(s_commit);
            targets.push(TOK_COMMIT);

            let zbt_lr = 0.015 * (32.0 / (self.spec.d_byte.max(32) as f32));
            self.zbt.update_on_commit(
                raw_keys,
                chosen_utf8,
                &z_trunk_for_zbt,
                &hidden_states,
                &targets,
                zbt_lr,
            );
            self.zbt_updates += 1;
        }

        // Preserve streaming context across consecutive clauses, re-priming from the
        // tail of recent committed text once the drift threshold is reached.
        self.recent_committed_text.push_str(chosen_utf8);
        if self.recent_committed_text.len() > MAX_SURROUNDING_CONTEXT_BYTES {
            let tail =
                utf8_tail_slice(&self.recent_committed_text, MAX_SURROUNDING_CONTEXT_BYTES)
                    .to_string();
            self.recent_committed_text = tail;
        }
        self.last_surrounding_context = self.recent_committed_text.clone();

        let observed_bytes = 2usize
            .saturating_add(raw_keys.len())
            .saturating_add(chosen_bytes.len())
            .saturating_add(1);
        self.clauses_since_reprime += 1;
        self.bytes_since_reprime = self.bytes_since_reprime.saturating_add(observed_bytes);

        if self.clauses_since_reprime >= MAX_CLAUSES_BEFORE_REPRIME
            || self.bytes_since_reprime >= MAX_BYTES_BEFORE_REPRIME
        {
            let tail = self.recent_committed_text.clone();
            self.prime_utf8_bytes(&tail);
        } else {
            self.bw_state = bw;
            self.tr_state = tr;
        }

        self.committed_clauses += 1;
        self.last_latency_us = t0.elapsed().as_micros() as u64;
        self.stats()
    }

    /// Explicitly teaches a user-corrected `(raw_keys -> chosen_utf8)` conversion with
    /// reinforced ZBT fast-weight adaptation and conflicting-slot eviction in episodic memory.
    pub fn teach_clause(&mut self, raw_keys: &[u8], chosen_utf8: &str) -> EngineStats {
        let t0 = Instant::now();
        let mut bw = self.bw_state.clone();
        let mut tr = self.tr_state.clone();

        self.observe_preedit(raw_keys, &mut bw, &mut tr);
        let z_trunk_for_zbt = bw.active_plan.h_plan.clone();

        let chosen_bytes = chosen_utf8.as_bytes();
        let mut hidden_states = Vec::with_capacity(chosen_bytes.len() + 1);
        let mut targets = Vec::with_capacity(chosen_bytes.len() + 1);

        for &b in chosen_bytes {
            let s_byte = self.observe_byte(b, &mut bw, &mut tr);
            hidden_states.push(s_byte);
            targets.push(b);
        }
        let s_commit = self.observe_byte(TOK_COMMIT, &mut bw, &mut tr);
        hidden_states.push(s_commit);
        targets.push(TOK_COMMIT);

        let teach_lr = 0.045 * (32.0 / (self.spec.d_byte.max(32) as f32));
        self.zbt.update_on_commit(
            raw_keys,
            chosen_utf8,
            &z_trunk_for_zbt,
            &hidden_states,
            &targets,
            teach_lr,
        );
        self.zbt.teach_episodic(raw_keys, chosen_utf8, 16);

        self.recent_committed_text.push_str(chosen_utf8);
        if self.recent_committed_text.len() > MAX_SURROUNDING_CONTEXT_BYTES {
            let tail =
                utf8_tail_slice(&self.recent_committed_text, MAX_SURROUNDING_CONTEXT_BYTES)
                    .to_string();
            self.recent_committed_text = tail;
        }
        self.last_surrounding_context = self.recent_committed_text.clone();
        self.reset_streaming_state();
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

    #[test]
    fn zbt_episodic_ring_capacity_256_and_legacy_import() {
        let spec = Galois03aArchSpec::micro();
        assert_eq!(spec.r_fast, 16);
        let mut z = ZbtState::new(&spec);
        assert_eq!(z.episodic_ring.len(), 256);

        for i in 0..256u32 {
            let key = format!("k{i:03}");
            let val = format!("語{i:03}");
            z.record_episodic(key.as_bytes(), &val);
        }
        assert_eq!(
            z.lookup_episodic(b"k000").first().map(|(s, _)| s.as_str()),
            Some("語000")
        );
        assert_eq!(
            z.lookup_episodic(b"k255").first().map(|(s, _)| s.as_str()),
            Some("語255")
        );

        // 257th wraps around slot 0
        z.record_episodic(b"k256", "語256");
        assert!(z.lookup_episodic(b"k000").is_empty());
        assert_eq!(
            z.lookup_episodic(b"k256").first().map(|(s, _)| s.as_str()),
            Some("語256")
        );

        // Import legacy 16-slot episodic_ring tensor into 256-slot ZbtState
        let mut legacy_delta = z.export_delta();
        let row_floats = 3 + crate::zbt::EPISODIC_KEY_CAP + crate::zbt::EPISODIC_VAL_CAP;
        let legacy_rows = 16usize;
        let mut legacy_buf = vec![0.0f32; legacy_rows * row_floats];
        let key = b"tok";
        let val = "東京".as_bytes();
        legacy_buf[0] = key.len() as f32;
        legacy_buf[1] = val.len() as f32;
        legacy_buf[2] = 5.0;
        for (i, &b) in key.iter().enumerate() {
            legacy_buf[3 + i] = b as f32;
        }
        for (i, &b) in val.iter().enumerate() {
            legacy_buf[3 + crate::zbt::EPISODIC_KEY_CAP + i] = b as f32;
        }
        legacy_delta.commit_count = 16;
        if let Some(rec) = legacy_delta
            .adapters
            .iter_mut()
            .find(|t| t.name == "zbt.episodic_ring")
        {
            *rec = halfcut_format::TensorRecord::from_f32(
                "zbt.episodic_ring",
                vec![legacy_rows, row_floats],
                &legacy_buf,
            );
        }

        let mut restored = ZbtState::new(&spec);
        restored
            .import_delta(&legacy_delta)
            .expect("legacy episodic_ring import should succeed");
        assert_eq!(restored.episodic_ring.len(), 256);
        assert_eq!(restored.lookup_episodic(b"tok"), vec![("東京".to_string(), 5)]);
        assert_eq!(restored.episodic_cursor, 16);
    }

    #[test]
    fn zbt_prefix_lookup_forget_and_suppress() {
        let mut engine = HalfcutEngine::new_random_micro(314);
        engine.commit_clause(b"shin", "新");
        engine.commit_clause(b"shinjuku", "新宿");
        engine.commit_clause(b"shinjuku", "新宿");
        engine.commit_clause(b"shinagawa", "品川");

        let pref = engine.lookup_episodic_prefix(b"shin", 10);
        assert_eq!(pref.len(), 3);
        assert_eq!(pref[0], ("shinjuku".to_string(), "新宿".to_string()));
        assert_eq!(pref[1], ("shinagawa".to_string(), "品川".to_string()));
        assert_eq!(pref[2], ("shin".to_string(), "新".to_string()));

        // Forget exact pair -> removed and suppressed
        assert!(engine.forget_learned(b"shinjuku", "新宿"));
        assert!(engine.zbt.is_suppressed(b"shinjuku", "新宿"));
        assert!(engine.lookup_episodic(b"shinjuku").is_empty());
        assert_eq!(engine.lookup_episodic_prefix(b"shin", 10).len(), 2);

        // Normal commit does not re-learn suppressed pair
        engine.commit_clause(b"shinjuku", "新宿");
        assert!(engine.lookup_episodic(b"shinjuku").is_empty());

        // Explicit teach lifts suppression
        engine.teach_clause(b"shinjuku", "新宿");
        assert!(!engine.zbt.is_suppressed(b"shinjuku", "新宿"));
        assert!(!engine.lookup_episodic(b"shinjuku").is_empty());

        // Empty raw_keys forgets by surface match
        assert!(engine.forget_learned(b"", "品川"));
        assert!(engine.lookup_episodic(b"shinagawa").is_empty());
        assert!(engine.zbt.is_suppressed(b"shinagawa", "品川"));
    }

    #[test]
    fn secret_mode_commit_does_not_learn_zbt() {
        let mut engine = HalfcutEngine::new_random_micro(777);
        let before_delta = engine.export_zbt_delta();
        let st = engine.commit_clause_with_options(b"himitsu", "秘密のパスワード", false);
        let after_delta = engine.export_zbt_delta();

        assert_eq!(st.committed_clauses, 1);
        assert_eq!(st.zbt_updates, 0);
        assert_eq!(before_delta, after_delta);
        assert!(engine.lookup_episodic(b"himitsu").is_empty());
    }

    #[test]
    fn surrounding_context_and_context_retention_and_reset() {
        let mut engine = HalfcutEngine::new_random_micro(555);
        let base_score = engine.score_sequence(b"kyou", "今日");

        // Long multibyte UTF-8 text > 64 bytes must truncate safely on char boundary
        let long_ctx = "これは非常に長い日本語の直前テキストであり六十四バイトを確実に超える文脈文字列です。";
        assert!(long_ctx.len() > MAX_SURROUNDING_CONTEXT_BYTES);
        engine.prime_surrounding_context(long_ctx);
        assert!(engine.last_surrounding_context.len() <= MAX_SURROUNDING_CONTEXT_BYTES);
        assert!(engine.last_surrounding_context.is_char_boundary(0));

        let primed_score = engine.score_sequence(b"kyou", "今日");
        assert_ne!(base_score, primed_score);

        // Repeating the same surrounding text is a no-op
        let snap_after_prime = engine.snapshot();
        engine.prime_surrounding_context(long_ctx);
        assert_eq!(
            engine.score_sequence(b"kyou", "今日"),
            primed_score
        );
        assert_eq!(
            engine.tr_state.word_pos,
            snap_after_prime.word_trunk.word_pos
        );

        // Commit (even without ZBT learning) retains streaming context across clauses
        engine.reset_stream_context();
        let initial_word_pos = engine.tr_state.word_pos;
        assert_eq!(engine.score_sequence(b"kyou", "今日"), base_score);
        engine.commit_clause_with_options(b"ashita", "明日", false);
        let after_secret_commit_score = engine.score_sequence(b"kyou", "今日");
        assert_ne!(after_secret_commit_score, base_score);
        engine.reset_stream_context();
        assert_eq!(engine.score_sequence(b"kyou", "今日"), base_score);
        assert_eq!(engine.tr_state.word_pos, initial_word_pos);

        // Stream context reset preserves ZBT learning while resetting streaming state
        engine.commit_clause(b"ashita", "明日");
        assert_ne!(engine.score_sequence(b"kyou", "今日"), base_score);
        engine.reset_stream_context();
        assert!(!engine.lookup_episodic(b"ashita").is_empty());
        assert_eq!(engine.tr_state.word_pos, initial_word_pos);

        // Commit >= 8 clauses triggers drift re-prime without error
        for i in 0..10u32 {
            let k = format!("w{i}");
            let v = format!("語{i}");
            engine.commit_clause(k.as_bytes(), &v);
        }
        assert!(engine.clauses_since_reprime < MAX_CLAUSES_BEFORE_REPRIME);

        // Full reset clears ZBT, episodic, suppressed, and streaming state
        engine.forget_learned(b"w0", "語0");
        engine.reset_learning();
        assert!(engine.lookup_episodic(b"ashita").is_empty());
        assert!(engine.zbt.suppressed.is_empty());
        assert_eq!(engine.stats().zbt_updates, 0);
        assert_eq!(engine.stats().committed_clauses, 0);
        assert!(engine.zbt.ctx_a.iter().all(|&v| v == 0.0));
        assert!(engine.zbt.ctx_b.iter().all(|&v| v == 0.0));
        assert!(engine.zbt.nibble_a.iter().all(|&v| v == 0.0));
        assert!(engine.zbt.nibble_b.iter().all(|&v| v == 0.0));
        assert_eq!(engine.score_sequence(b"kyou", "今日"), base_score);
    }
}
