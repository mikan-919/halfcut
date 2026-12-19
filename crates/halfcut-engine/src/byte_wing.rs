//! `ByteWing`: Left byte encoder (window 4), delayed 128-slot U-MES-KV Copy Bridge,
//! and Right byte decoder (window 6) with 4-order causal Engram and split nibble head.

use halfcut_dfa::{MAX_B_PER_WORD, fnv1a_bytes};
use halfcut_format::{Galois03aArchSpec, HcptBundle, TensorRecord};
use halfcut_tensor::{
    WeightMatrix, axpy_inplace, dot_f32, relu2_inplace, rmsnorm, rope_inplace, softmax_inplace,
};

use crate::helpers::{
    RMS_EPS, Rng64, load_mat, load_vec, push_mat, push_vec, ring_swa_attend, sigmoid,
};
use crate::state::{
    ByteWingState, RingKvCache, UMES_BANK_LEN, UMES_HD, UMES_HEADS, UMES_SLOTS, UMES_TOTAL_DIM,
};

const ENGRAM_BUCKETS: usize = 4096;
const ENGRAM_ORDERS: [usize; 4] = [2, 3, 4, 6];
const PREFIX_VOCAB: usize = 257;

#[derive(Clone, Debug)]
pub struct ByteBlockWeights {
    pub norm1: Vec<f32>,
    pub w_qkv: WeightMatrix,
    pub w_o: WeightMatrix,
    pub norm2: Vec<f32>,
    pub w_up: WeightMatrix,
    pub w_down: WeightMatrix,
}

impl ByteBlockWeights {
    fn new_random(spec: &Galois03aArchSpec, rng: &mut Rng64) -> Self {
        let d = spec.d_byte as usize;
        let f = spec.ffn_byte as usize;
        let s = 1.0 / (d as f32).sqrt();
        let sf = 1.0 / (f as f32).sqrt();
        Self {
            norm1: vec![1.0; d],
            w_qkv: rng.rand_matrix(3 * d, d, s),
            w_o: rng.rand_matrix(d, d, s * 0.5),
            norm2: vec![1.0; d],
            w_up: rng.rand_matrix(f, d, s),
            w_down: rng.rand_matrix(d, f, sf * 0.5),
        }
    }

    fn from_hcpt(bundle: &HcptBundle, prefix: &str, d: usize, f: usize) -> Result<Self, String> {
        let up_name = format!("{prefix}.w_up");
        let f_actual = bundle
            .get(&up_name)
            .and_then(|rec| rec.shape.first().copied())
            .filter(|&rows| rows > 0)
            .unwrap_or(f);
        Ok(Self {
            norm1: load_vec(bundle, &format!("{prefix}.norm1"), d)?,
            w_qkv: load_mat(bundle, &format!("{prefix}.w_qkv"), 3 * d, d)?,
            w_o: load_mat(bundle, &format!("{prefix}.w_o"), d, d)?,
            norm2: load_vec(bundle, &format!("{prefix}.norm2"), d)?,
            w_up: load_mat(bundle, &up_name, f_actual, d)?,
            w_down: load_mat(bundle, &format!("{prefix}.w_down"), d, f_actual)?,
        })
    }

    fn save_hcpt(&self, tensors: &mut Vec<TensorRecord>, prefix: &str) {
        push_vec(
            tensors,
            format!("{prefix}.norm1"),
            vec![self.norm1.len()],
            &self.norm1,
        );
        push_mat(tensors, format!("{prefix}.w_qkv"), &self.w_qkv);
        push_mat(tensors, format!("{prefix}.w_o"), &self.w_o);
        push_vec(
            tensors,
            format!("{prefix}.norm2"),
            vec![self.norm2.len()],
            &self.norm2,
        );
        push_mat(tensors, format!("{prefix}.w_up"), &self.w_up);
        push_mat(tensors, format!("{prefix}.w_down"), &self.w_down);
    }

    fn forward_step(
        &self,
        x: &mut [f32],
        cache: &mut RingKvCache,
        pos: usize,
        num_heads: usize,
        rope_base: f32,
    ) {
        let d = x.len();
        let hd = d / num_heads;
        let mut h = vec![0.0; d];
        rmsnorm(x, &self.norm1, RMS_EPS, &mut h);

        let mut qkv = vec![0.0; 3 * d];
        self.w_qkv.gemv(&h, &mut qkv);
        let (q_slice, kv_slice) = qkv.split_at_mut(d);
        let (k_slice, v_slice) = kv_slice.split_at_mut(d);

        rope_inplace(q_slice, hd, pos, rope_base);
        rope_inplace(k_slice, hd, pos, rope_base);

        cache.push(k_slice, v_slice, pos);

        let mut attn = vec![0.0; d];
        ring_swa_attend(q_slice, &cache.k, &cache.v, cache.len, d, num_heads, &mut attn);
        let mut attn_o = vec![0.0; d];
        self.w_o.gemv(&attn, &mut attn_o);
        axpy_inplace(x, &attn_o, 1.0);

        rmsnorm(x, &self.norm2, RMS_EPS, &mut h);
        let f = self.w_up.rows();
        let mut up = vec![0.0; f];
        self.w_up.gemv(&h, &mut up);
        relu2_inplace(&mut up);
        let mut down = vec![0.0; d];
        self.w_down.gemv(&up, &mut down);
        axpy_inplace(x, &down, 1.0);
    }
}

#[derive(Clone, Debug)]
pub struct ByteWing {
    pub d_byte: usize,
    pub h_byte: usize,
    pub hd_eng: usize,
    pub rope_base: f32,

    pub byte_emb: WeightMatrix,
    pub left: Vec<ByteBlockWeights>,
    pub w_word_pack: WeightMatrix,
    pub norm_word_left: Vec<f32>,

    pub norm_umes_w: Vec<f32>,
    pub w_umes_k: WeightMatrix,
    pub w_umes_v: WeightMatrix,
    pub w_umes_beta: WeightMatrix,
    pub umes_proto: Vec<f32>,
    pub umes_init_k: Vec<f32>,
    pub umes_init_v: Vec<f32>,
    pub w_bos: Vec<f32>,
    pub norm_prev_word: Vec<f32>,
    pub w_prev_word: WeightMatrix,
    pub norm_umes_q: Vec<f32>,
    pub w_umes_q: WeightMatrix,
    pub w_umes_out: WeightMatrix,

    pub byte_bos: Vec<f32>,
    pub prefix_emb0: WeightMatrix,
    pub prefix_emb1: WeightMatrix,
    pub prefix_emb2: WeightMatrix,
    pub engram: [WeightMatrix; 4],
    pub w_engram_proj: WeightMatrix,
    pub byte_word_slot_emb: WeightMatrix,
    pub right: Vec<ByteBlockWeights>,
    pub norm_head: Vec<f32>,
    pub w_hi: WeightMatrix,
    pub w_lo: WeightMatrix,
}

impl ByteWing {
    pub fn new_random(spec: &Galois03aArchSpec, rng: &mut Rng64) -> Self {
        let d = spec.d_byte as usize;
        let hd_eng = spec.engram_hd();
        let s = 1.0 / (d as f32).sqrt();
        let s_pack = 1.0 / ((MAX_B_PER_WORD * d) as f32).sqrt();
        let s_eng = 1.0 / ((4 * hd_eng) as f32).sqrt();
        let s_umes = 1.0 / (UMES_TOTAL_DIM as f32).sqrt();

        let left = (0..spec.n_byte_left)
            .map(|_| ByteBlockWeights::new_random(spec, rng))
            .collect();
        let right = (0..spec.n_byte_right)
            .map(|_| ByteBlockWeights::new_random(spec, rng))
            .collect();

        Self {
            d_byte: d,
            h_byte: spec.h_byte as usize,
            hd_eng,
            rope_base: spec.rope_base,

            byte_emb: rng.rand_matrix(256, d, s),
            left,
            w_word_pack: rng.rand_matrix(d, MAX_B_PER_WORD * d, s_pack),
            norm_word_left: vec![1.0; d],

            norm_umes_w: vec![1.0; d],
            w_umes_k: rng.rand_matrix(UMES_TOTAL_DIM, d, s),
            w_umes_v: rng.rand_matrix(UMES_TOTAL_DIM, d, s),
            w_umes_beta: rng.rand_matrix(UMES_HEADS, d, s),
            umes_proto: rng.rand_vec(UMES_BANK_LEN, 0.05),
            umes_init_k: rng.rand_vec(UMES_BANK_LEN, 0.05),
            umes_init_v: rng.rand_vec(UMES_BANK_LEN, 0.05),
            w_bos: rng.rand_vec(d, s),
            norm_prev_word: vec![1.0; d],
            w_prev_word: rng.rand_matrix(d, d, s * 0.5),
            norm_umes_q: vec![1.0; d],
            w_umes_q: rng.rand_matrix(UMES_TOTAL_DIM, d, s),
            w_umes_out: rng.rand_matrix(d, UMES_TOTAL_DIM, s_umes * 0.5),

            byte_bos: rng.rand_vec(d, s),
            prefix_emb0: rng.rand_matrix(PREFIX_VOCAB, d, s * 0.5),
            prefix_emb1: rng.rand_matrix(PREFIX_VOCAB, d, s * 0.5),
            prefix_emb2: rng.rand_matrix(PREFIX_VOCAB, d, s * 0.5),
            engram: [
                rng.rand_matrix(ENGRAM_BUCKETS, hd_eng, 0.05),
                rng.rand_matrix(ENGRAM_BUCKETS, hd_eng, 0.05),
                rng.rand_matrix(ENGRAM_BUCKETS, hd_eng, 0.05),
                rng.rand_matrix(ENGRAM_BUCKETS, hd_eng, 0.05),
            ],
            w_engram_proj: rng.rand_matrix(d, 4 * hd_eng, s_eng * 0.5),
            byte_word_slot_emb: rng.rand_matrix(MAX_B_PER_WORD, d, s * 0.5),
            right,
            norm_head: vec![1.0; d],
            w_hi: rng.rand_matrix(16, d, s * 0.5),
            w_lo: rng.rand_matrix(256, d, s * 0.5),
        }
    }

    pub fn from_hcpt(bundle: &HcptBundle) -> Result<Self, String> {
        let spec = &bundle.spec;
        let d = spec.d_byte as usize;
        let f = spec.ffn_byte as usize;
        let hd_eng = spec.engram_hd();

        let mut left = Vec::with_capacity(spec.n_byte_left as usize);
        for i in 0..spec.n_byte_left {
            left.push(ByteBlockWeights::from_hcpt(
                bundle,
                &format!("bw.left.{i}"),
                d,
                f,
            )?);
        }
        let mut right = Vec::with_capacity(spec.n_byte_right as usize);
        for i in 0..spec.n_byte_right {
            right.push(ByteBlockWeights::from_hcpt(
                bundle,
                &format!("bw.right.{i}"),
                d,
                f,
            )?);
        }

        Ok(Self {
            d_byte: d,
            h_byte: spec.h_byte as usize,
            hd_eng,
            rope_base: spec.rope_base,

            byte_emb: load_mat(bundle, "bw.byte_emb", 256, d)?,
            left,
            w_word_pack: load_mat(bundle, "bw.w_word_pack", d, MAX_B_PER_WORD * d)?,
            norm_word_left: load_vec(bundle, "bw.norm_word_left", d)?,

            norm_umes_w: load_vec(bundle, "bw.norm_umes_w", d)?,
            w_umes_k: load_mat(bundle, "bw.w_umes_k", UMES_TOTAL_DIM, d)?,
            w_umes_v: load_mat(bundle, "bw.w_umes_v", UMES_TOTAL_DIM, d)?,
            w_umes_beta: load_mat(bundle, "bw.w_umes_beta", UMES_HEADS, d)?,
            umes_proto: load_vec(bundle, "bw.umes_proto", UMES_BANK_LEN)?,
            umes_init_k: load_vec(bundle, "bw.umes_init_k", UMES_BANK_LEN)?,
            umes_init_v: load_vec(bundle, "bw.umes_init_v", UMES_BANK_LEN)?,
            w_bos: load_vec(bundle, "bw.w_bos", d)?,
            norm_prev_word: load_vec(bundle, "bw.norm_prev_word", d)?,
            w_prev_word: load_mat(bundle, "bw.w_prev_word", d, d)?,
            norm_umes_q: load_vec(bundle, "bw.norm_umes_q", d)?,
            w_umes_q: load_mat(bundle, "bw.w_umes_q", UMES_TOTAL_DIM, d)?,
            w_umes_out: load_mat(bundle, "bw.w_umes_out", d, UMES_TOTAL_DIM)?,

            byte_bos: load_vec(bundle, "bw.byte_bos", d)?,
            prefix_emb0: load_mat(bundle, "bw.prefix_emb0", PREFIX_VOCAB, d)?,
            prefix_emb1: load_mat(bundle, "bw.prefix_emb1", PREFIX_VOCAB, d)?,
            prefix_emb2: load_mat(bundle, "bw.prefix_emb2", PREFIX_VOCAB, d)?,
            engram: [
                load_mat(bundle, "bw.engram0", ENGRAM_BUCKETS, hd_eng)?,
                load_mat(bundle, "bw.engram1", ENGRAM_BUCKETS, hd_eng)?,
                load_mat(bundle, "bw.engram2", ENGRAM_BUCKETS, hd_eng)?,
                load_mat(bundle, "bw.engram3", ENGRAM_BUCKETS, hd_eng)?,
            ],
            w_engram_proj: load_mat(bundle, "bw.w_engram_proj", d, 4 * hd_eng)?,
            byte_word_slot_emb: load_mat(bundle, "bw.byte_word_slot_emb", MAX_B_PER_WORD, d)?,
            right,
            norm_head: load_vec(bundle, "bw.norm_head", d)?,
            w_hi: load_mat(bundle, "bw.w_hi", 16, d)?,
            w_lo: load_mat(bundle, "bw.w_lo", 256, d)?,
        })
    }

    pub fn save_hcpt(&self, tensors: &mut Vec<TensorRecord>) {
        push_mat(tensors, "bw.byte_emb", &self.byte_emb);
        for (i, blk) in self.left.iter().enumerate() {
            blk.save_hcpt(tensors, &format!("bw.left.{i}"));
        }
        push_mat(tensors, "bw.w_word_pack", &self.w_word_pack);
        push_vec(
            tensors,
            "bw.norm_word_left",
            vec![self.norm_word_left.len()],
            &self.norm_word_left,
        );

        push_vec(
            tensors,
            "bw.norm_umes_w",
            vec![self.norm_umes_w.len()],
            &self.norm_umes_w,
        );
        push_mat(tensors, "bw.w_umes_k", &self.w_umes_k);
        push_mat(tensors, "bw.w_umes_v", &self.w_umes_v);
        push_mat(tensors, "bw.w_umes_beta", &self.w_umes_beta);
        push_vec(
            tensors,
            "bw.umes_proto",
            vec![self.umes_proto.len()],
            &self.umes_proto,
        );
        push_vec(
            tensors,
            "bw.umes_init_k",
            vec![self.umes_init_k.len()],
            &self.umes_init_k,
        );
        push_vec(
            tensors,
            "bw.umes_init_v",
            vec![self.umes_init_v.len()],
            &self.umes_init_v,
        );
        push_vec(tensors, "bw.w_bos", vec![self.w_bos.len()], &self.w_bos);
        push_vec(
            tensors,
            "bw.norm_prev_word",
            vec![self.norm_prev_word.len()],
            &self.norm_prev_word,
        );
        push_mat(tensors, "bw.w_prev_word", &self.w_prev_word);
        push_vec(
            tensors,
            "bw.norm_umes_q",
            vec![self.norm_umes_q.len()],
            &self.norm_umes_q,
        );
        push_mat(tensors, "bw.w_umes_q", &self.w_umes_q);
        push_mat(tensors, "bw.w_umes_out", &self.w_umes_out);

        push_vec(
            tensors,
            "bw.byte_bos",
            vec![self.byte_bos.len()],
            &self.byte_bos,
        );
        push_mat(tensors, "bw.prefix_emb0", &self.prefix_emb0);
        push_mat(tensors, "bw.prefix_emb1", &self.prefix_emb1);
        push_mat(tensors, "bw.prefix_emb2", &self.prefix_emb2);
        for (i, mat) in self.engram.iter().enumerate() {
            push_mat(tensors, format!("bw.engram{i}"), mat);
        }
        push_mat(tensors, "bw.w_engram_proj", &self.w_engram_proj);
        push_mat(tensors, "bw.byte_word_slot_emb", &self.byte_word_slot_emb);
        for (i, blk) in self.right.iter().enumerate() {
            blk.save_hcpt(tensors, &format!("bw.right.{i}"));
        }
        push_vec(
            tensors,
            "bw.norm_head",
            vec![self.norm_head.len()],
            &self.norm_head,
        );
        push_mat(tensors, "bw.w_hi", &self.w_hi);
        push_mat(tensors, "bw.w_lo", &self.w_lo);
    }

    fn embed_row(mat: &WeightMatrix, row: usize, out: &mut [f32]) {
        let cols = mat.cols();
        let data = mat.to_f32_vec();
        let r = row.min(mat.rows().saturating_sub(1));
        out.copy_from_slice(&data[r * cols..(r + 1) * cols]);
    }

    pub fn step_left_byte(&self, byte: u8, state: &mut ByteWingState) -> Option<Vec<f32>> {
        let d = self.d_byte;
        let mut x = vec![0.0; d];
        Self::embed_row(&self.byte_emb, byte as usize, &mut x);

        let pos = state.left_pos;
        for (i, blk) in self.left.iter().enumerate() {
            blk.forward_step(
                &mut x,
                &mut state.left_caches[i],
                pos,
                self.h_byte,
                self.rope_base,
            );
        }
        state.left_pos = state.left_pos.wrapping_add(1);

        self.write_umes(&x, state);

        if state.word_buf_len < MAX_B_PER_WORD {
            let off = state.word_buf_len * d;
            state.word_buf[off..off + d].copy_from_slice(&x);
            state.word_buf_len += 1;
        }

        if state.cutter.push_byte(byte).is_some() {
            Some(self.flush_word(state))
        } else {
            None
        }
    }

    pub fn flush_word(&self, state: &mut ByteWingState) -> Vec<f32> {
        let d = self.d_byte;
        let mut packed_out = vec![0.0; d];
        if state.word_buf_len == 0 {
            let _ = state.cutter.flush_tail();
            packed_out.copy_from_slice(&self.w_bos);
            return packed_out;
        }
        let _ = state.cutter.flush_tail();
        let mut tmp = vec![0.0; d];
        self.w_word_pack.gemv(&state.word_buf, &mut tmp);
        rmsnorm(&tmp, &self.norm_word_left, RMS_EPS, &mut packed_out);

        state.prev_word_vec.copy_from_slice(&packed_out);
        state.word_buf.fill(0.0);
        state.word_buf_len = 0;
        packed_out
    }

    fn write_umes(&self, x: &[f32], state: &mut ByteWingState) {
        let d = self.d_byte;
        let mut xn = vec![0.0; d];
        rmsnorm(x, &self.norm_umes_w, RMS_EPS, &mut xn);

        let mut k = vec![0.0; UMES_TOTAL_DIM];
        let mut v = vec![0.0; UMES_TOTAL_DIM];
        let mut beta_raw = vec![0.0; UMES_HEADS];
        self.w_umes_k.gemv(&xn, &mut k);
        self.w_umes_v.gemv(&xn, &mut v);
        self.w_umes_beta.gemv(&xn, &mut beta_raw);

        for h in 0..UMES_HEADS {
            let beta = sigmoid(beta_raw[h]);
            let slot = state.umes.write_slot[h];
            let bank_off = (h * UMES_SLOTS + slot) * UMES_HD;
            let h_off = h * UMES_HD;
            for i in 0..UMES_HD {
                let idx = bank_off + i;
                state.umes.k[idx] = (1.0 - beta) * state.umes.k[idx]
                    + beta * (k[h_off + i] + self.umes_proto[idx]);
                state.umes.v[idx] = (1.0 - beta) * state.umes.v[idx] + beta * v[h_off + i];
            }
            state.umes.write_slot[h] = (slot + 1) % UMES_SLOTS;
        }
    }

    fn read_umes(&self, query_x: &[f32], state: &ByteWingState, out: &mut [f32]) {
        let d = self.d_byte;
        let mut qn = vec![0.0; d];
        rmsnorm(query_x, &self.norm_umes_q, RMS_EPS, &mut qn);
        let mut q = vec![0.0; UMES_TOTAL_DIM];
        self.w_umes_q.gemv(&qn, &mut q);

        let scale = 1.0 / (UMES_HD as f32).sqrt();
        let mut read = vec![0.0; UMES_TOTAL_DIM];
        let mut scores = [0.0f32; UMES_SLOTS];
        for h in 0..UMES_HEADS {
            let h_off = h * UMES_HD;
            let q_h = &q[h_off..h_off + UMES_HD];
            for (s, sc) in scores.iter_mut().enumerate() {
                let off = (h * UMES_SLOTS + s) * UMES_HD;
                *sc = dot_f32(q_h, &state.umes.k[off..off + UMES_HD]) * scale;
            }
            softmax_inplace(&mut scores);
            for (s, &w) in scores.iter().enumerate() {
                let off = (h * UMES_SLOTS + s) * UMES_HD;
                for i in 0..UMES_HD {
                    read[h_off + i] += w * state.umes.v[off + i];
                }
            }
        }
        self.w_umes_out.gemv(&read, out);
    }

    pub fn step_right_hidden(&self, state: &mut ByteWingState) -> Vec<f32> {
        let d = self.d_byte;
        let mut x = state.active_byte_ctx.clone();

        if state.right_pos == 0 {
            axpy_inplace(&mut x, &self.byte_bos, 1.0);
        }
        let mut pw_norm = vec![0.0; d];
        rmsnorm(&state.prev_word_vec, &self.norm_prev_word, RMS_EPS, &mut pw_norm);
        self.w_prev_word.gemv_add(&pw_norm, &mut x);

        let mut emb_tmp = vec![0.0; d];
        Self::embed_row(&self.prefix_emb0, state.hist_bytes[0] as usize, &mut emb_tmp);
        axpy_inplace(&mut x, &emb_tmp, 1.0);
        Self::embed_row(&self.prefix_emb1, state.hist_bytes[1] as usize, &mut emb_tmp);
        axpy_inplace(&mut x, &emb_tmp, 1.0);
        Self::embed_row(&self.prefix_emb2, state.hist_bytes[2] as usize, &mut emb_tmp);
        axpy_inplace(&mut x, &emb_tmp, 1.0);

        let mut eng_concat = vec![0.0; 4 * self.hd_eng];
        let mut hist_u8 = [0u8; 6];
        let n_hist = state.hist_len.min(6);
        for (i, slot) in hist_u8.iter_mut().enumerate().take(n_hist) {
            *slot = (state.hist_bytes[i] & 0xFF) as u8;
        }
        for (oi, &order) in ENGRAM_ORDERS.iter().enumerate() {
            let take = order.min(n_hist);
            let h = fnv1a_bytes(0x5A3C_9E17 ^ (oi as u32).wrapping_mul(0x9E37), &hist_u8[..take]);
            let bucket = (h as usize) % ENGRAM_BUCKETS;
            let row = self.engram[oi].to_f32_vec();
            let off = bucket * self.hd_eng;
            eng_concat[oi * self.hd_eng..(oi + 1) * self.hd_eng]
                .copy_from_slice(&row[off..off + self.hd_eng]);
        }
        self.w_engram_proj.gemv_add(&eng_concat, &mut x);

        let slot = state.word_byte_slot.min(MAX_B_PER_WORD - 1);
        Self::embed_row(&self.byte_word_slot_emb, slot, &mut emb_tmp);
        axpy_inplace(&mut x, &emb_tmp, 1.0);
        let slot_off = slot * d;
        axpy_inplace(&mut x, &state.active_word_slots[slot_off..slot_off + d], 1.0);

        let pos = state.right_pos;
        for (i, blk) in self.right.iter().enumerate() {
            blk.forward_step(
                &mut x,
                &mut state.right_caches[i],
                pos,
                self.h_byte,
                self.rope_base,
            );
        }
        state.right_pos = state.right_pos.wrapping_add(1);
        state.word_byte_slot = (state.word_byte_slot + 1) % MAX_B_PER_WORD;

        let mut umes_res = vec![0.0; d];
        self.read_umes(&x, state, &mut umes_res);
        axpy_inplace(&mut x, &umes_res, 1.0);

        let mut h_out = vec![0.0; d];
        rmsnorm(&x, &self.norm_head, RMS_EPS, &mut h_out);
        h_out
    }

    pub fn split_nibble_logits(
        &self,
        h_out: &[f32],
        hi_out: &mut [f32; 16],
        lo_out: &mut [f32; 256],
    ) {
        self.w_hi.gemv(h_out, hi_out);
        self.w_lo.gemv(h_out, lo_out);
    }

    pub fn combine_nibbles(hi: &[f32; 16], lo: &[f32; 256], logits: &mut [f32; 256]) {
        for (b, l) in logits.iter_mut().enumerate() {
            *l = hi[b >> 4] + lo[b];
        }
    }
}
