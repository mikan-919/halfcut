//! `ByteWing`: Left byte encoder (window 4), delayed `m' <= M - 2` 128-slot `U-MES-KV`
//! Copy Bridge, and Right byte decoder (window 6) with 4-order 64-bit causal Engram and
//! hierarchical full-rank `16 x 16` UTF-8 DFA nibble log-prob head (`Galois-03a` 1:1 parity).

use halfcut_dfa::{MAX_B_PER_WORD, UTF8_DFA};
use halfcut_format::{Galois03aArchSpec, HcptBundle, TensorRecord};
use halfcut_tensor::{
    WeightMatrix, axpy_inplace, dot_f32, log_softmax_16, relu2_inplace, rmsnorm, rope_inplace,
    softmax_inplace,
};

use crate::helpers::{
    RMS_EPS, Rng64, load_mat, load_vec, push_mat, push_vec, ring_swa_attend, sigmoid,
};
use crate::state::{
    ByteWingState, RingKvCache, UMES_BANK_LEN, UMES_HD, UMES_HEADS, UMES_MACRO_Q_CAP, UMES_SLOTS,
    UMES_TOTAL_DIM, UmesKvState, UmesWordWrite,
};
use crate::zbt::ZbtState;

const ENGRAM_BUCKETS: usize = 4096;
const ENGRAM_MASK: u64 = (ENGRAM_BUCKETS as u64) - 1;
const PREFIX_VOCAB: usize = 257;

#[inline]
fn g02_engram4_slots(hist_bytes: &[u16; 6]) -> [usize; 4] {
    let b1 = hist_bytes[0] as u64;
    let b2 = hist_bytes[1] as u64;
    let b3 = hist_bytes[2] as u64;
    let b4 = hist_bytes[3] as u64;
    let b5 = hist_bytes[4] as u64;
    let b6 = hist_bytes[5] as u64;

    let h2 = (b2
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b1.wrapping_mul(0xBF58_476D_1CE4_E5B9))
    .wrapping_mul(0x94D0_49BB_1331_11EB);
    let h3 = (b3.wrapping_mul(0xD6E8_FEB8_6659_FD93)
        ^ b2.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b1.wrapping_mul(0xBF58_476D_1CE4_E5B9))
    .wrapping_mul(0x94D0_49BB_1331_11EB);
    let h4 = (b4.wrapping_mul(0xA076_1D64_78BD_642F)
        ^ b3.wrapping_mul(0xE703_7ED1_A0B4_28DB)
        ^ b2.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b1.wrapping_mul(0xBF58_476D_1CE4_E5B9))
    .wrapping_mul(0xD6E8_FEB8_6659_FD93);
    let h6 = (b6.wrapping_mul(0x8EBC_6AF0_9C88_C6E3)
        ^ b5.wrapping_mul(0x5899_65CC_7537_4CC3)
        ^ b4.wrapping_mul(0xA076_1D64_78BD_642F)
        ^ b3.wrapping_mul(0xE703_7ED1_A0B4_28DB)
        ^ b2.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ b1.wrapping_mul(0xBF58_476D_1CE4_E5B9))
    .wrapping_mul(0x94D0_49BB_1331_11EB);

    [
        ((h2 >> 32) & ENGRAM_MASK) as usize,
        ((h3 >> 32) & ENGRAM_MASK) as usize,
        ((h4 >> 32) & ENGRAM_MASK) as usize,
        ((h6 >> 32) & ENGRAM_MASK) as usize,
    ]
}

#[inline]
fn utf8_dfa_valid_hi(state: u8, hi: usize) -> bool {
    let base = (hi << 4) as u8;
    for lo in 0u8..16u8 {
        if UTF8_DFA.is_valid(state, base | lo) {
            return true;
        }
    }
    false
}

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

    /// Computes `u_word_ctx[w] = q_src[w] + w_umes_out * read_umes(q_src[w])`
    /// where `q_src[w] = z_word_d2[w] + w_prev_word * rmsnorm(prev_w_left, norm_prev_word, 1e-6)`.
    pub fn compute_u_word_ctx(
        &self,
        z_word_d2: &[f32],
        prev_w_left: &[f32],
        umes: &UmesKvState,
        out_u: &mut [f32],
    ) {
        let d = self.d_byte;
        let mut w_prev_n = vec![0.0; d];
        rmsnorm(prev_w_left, &self.norm_prev_word, RMS_EPS, &mut w_prev_n);

        let mut q_src = z_word_d2.to_vec();
        self.w_prev_word.gemv_add(&w_prev_n, &mut q_src);

        let mut q_n = vec![0.0; d];
        rmsnorm(&q_src, &self.norm_umes_q, RMS_EPS, &mut q_n);
        let mut q_read = [0.0f32; UMES_TOTAL_DIM];
        self.w_umes_q.gemv(&q_n, &mut q_read);

        let scale = 1.0 / (UMES_HD as f32).sqrt(); // 0.25
        let mut y_copy = [0.0f32; UMES_TOTAL_DIM];
        let mut scores = [0.0f32; UMES_SLOTS];
        for h in 0..UMES_HEADS {
            let h_off = h * UMES_HD;
            let q_h = &q_read[h_off..h_off + UMES_HD];
            for (s, sc) in scores.iter_mut().enumerate() {
                let off = (h * UMES_SLOTS + s) * UMES_HD;
                *sc = dot_f32(q_h, &umes.k[off..off + UMES_HD]) * scale;
            }
            softmax_inplace(&mut scores);
            for (s, &w) in scores.iter().enumerate() {
                let off = (h * UMES_SLOTS + s) * UMES_HD;
                for i in 0..UMES_HD {
                    y_copy[h_off + i] += w * umes.v[off + i];
                }
            }
        }

        out_u.copy_from_slice(&q_src);
        self.w_umes_out.gemv_add(&y_copy, out_u);
    }

    /// Computes a word-level U-MES write entry `(kw, vw, beta_raw)` from completed `w_left`.
    pub fn build_umes_word_write(&self, w_left: &[f32]) -> UmesWordWrite {
        let d = self.d_byte;
        let mut wn = vec![0.0; d];
        rmsnorm(w_left, &self.norm_umes_w, RMS_EPS, &mut wn);
        let mut entry = UmesWordWrite::default();
        self.w_umes_k.gemv(&wn, &mut entry.kw);
        self.w_umes_v.gemv(&wn, &mut entry.vw);
        self.w_umes_beta.gemv(&wn, &mut entry.beta_raw);
        entry
    }

    /// Commits a single `UmesWordWrite` into `umes.k` / `umes.v` using prototype content addressing
    /// (`k_g02_delayed_umes_fwd_f32`).
    pub fn commit_umes_word_write(&self, entry: &UmesWordWrite, umes: &mut UmesKvState) {
        let scale = 1.0 / (UMES_HD as f32).sqrt(); // 0.25
        let mut scores = [0.0f32; UMES_SLOTS];
        for h in 0..UMES_HEADS {
            let beta = sigmoid(entry.beta_raw[h]);
            let h_off = h * UMES_HD;
            let kw_h = &entry.kw[h_off..h_off + UMES_HD];
            let vw_h = &entry.vw[h_off..h_off + UMES_HD];
            for (s, sc) in scores.iter_mut().enumerate() {
                let p_off = (h * UMES_SLOTS + s) * UMES_HD;
                *sc = dot_f32(&self.umes_proto[p_off..p_off + UMES_HD], kw_h) * scale;
            }
            softmax_inplace(&mut scores);
            for (s, &a_s) in scores.iter().enumerate() {
                let eta = beta * a_s;
                let keep = 1.0 - eta;
                let b_off = (h * UMES_SLOTS + s) * UMES_HD;
                for i in 0..UMES_HD {
                    umes.k[b_off + i] = keep * umes.k[b_off + i] + eta * kw_h[i];
                    umes.v[b_off + i] = keep * umes.v[b_off + i] + eta * vw_h[i];
                }
            }
        }
    }

    /// Enqueues a completed word into the current macro and rotates/commits `m - 2` when `macro_completed`.
    pub fn on_word_and_macro_boundary(
        &self,
        w_left: &[f32],
        macro_completed: bool,
        umes: &mut UmesKvState,
    ) {
        let entry = self.build_umes_word_write(w_left);
        if umes.cur_macro_len < UMES_MACRO_Q_CAP {
            umes.cur_macro[umes.cur_macro_len] = entry;
            umes.cur_macro_len += 1;
        }
        if macro_completed {
            if umes.has_prev_macro {
                let n = umes.prev_macro_len;
                let prev_copy = umes.prev_macro;
                for item in prev_copy.iter().take(n) {
                    self.commit_umes_word_write(item, umes);
                }
            }
            umes.prev_macro = umes.cur_macro;
            umes.prev_macro_len = umes.cur_macro_len;
            umes.has_prev_macro = true;
            umes.cur_macro_len = 0;
        }
    }

    fn build_dec_in(&self, state: &ByteWingState, out: &mut [f32]) {
        let d = self.d_byte;
        out.copy_from_slice(&state.last_x_byte_left);
        axpy_inplace(out, &state.active_u_word_ctx, 1.0);

        let mut emb_tmp = vec![0.0; d];
        let p0 = (state.hist_bytes[0] as usize).min(256);
        let p1 = (state.hist_bytes[1] as usize).min(256);
        let p2 = (state.hist_bytes[2] as usize).min(256);
        self.prefix_emb0.copy_row_to_f32(p0, &mut emb_tmp);
        axpy_inplace(out, &emb_tmp, 1.0);
        self.prefix_emb1.copy_row_to_f32(p1, &mut emb_tmp);
        axpy_inplace(out, &emb_tmp, 1.0);
        self.prefix_emb2.copy_row_to_f32(p2, &mut emb_tmp);
        axpy_inplace(out, &emb_tmp, 1.0);

        let slots = g02_engram4_slots(&state.hist_bytes);
        let mut eng_cat = vec![0.0; 4 * self.hd_eng];
        for (oi, &slot) in slots.iter().enumerate() {
            self.engram[oi].copy_row_to_f32(
                slot,
                &mut eng_cat[oi * self.hd_eng..(oi + 1) * self.hd_eng],
            );
        }
        self.w_engram_proj.gemv_add(&eng_cat, out);

        if state.word_byte_slot < MAX_B_PER_WORD {
            let slot = state.word_byte_slot;
            self.byte_word_slot_emb.copy_row_to_f32(slot, &mut emb_tmp);
            axpy_inplace(out, &emb_tmp, 1.0);
            let s_off = slot * d;
            axpy_inplace(out, &state.active_word_slots[s_off..s_off + d], 1.0);
        }
    }

    /// Evaluates `s_byte[t]` at `state.byte_pos` without mutating `state.right_caches`.
    pub fn peek_right_hidden(&self, state: &ByteWingState) -> Vec<f32> {
        let d = self.d_byte;
        let mut x = vec![0.0; d];
        self.build_dec_in(state, &mut x);

        let pos = state.byte_pos;
        let mut caches = state.right_caches.clone();
        for (i, blk) in self.right.iter().enumerate() {
            blk.forward_step(&mut x, &mut caches[i], pos, self.h_byte, self.rope_base);
        }
        let mut s_byte = vec![0.0; d];
        rmsnorm(&x, &self.norm_head, RMS_EPS, &mut s_byte);
        s_byte
    }

    /// Advances `state.right_caches` at `state.byte_pos` and returns `s_byte[t]`.
    pub fn advance_right_hidden(&self, state: &mut ByteWingState) -> Vec<f32> {
        let d = self.d_byte;
        let mut x = vec![0.0; d];
        self.build_dec_in(state, &mut x);

        let pos = state.byte_pos;
        for (i, blk) in self.right.iter().enumerate() {
            blk.forward_step(
                &mut x,
                &mut state.right_caches[i],
                pos,
                self.h_byte,
                self.rope_base,
            );
        }
        let mut s_byte = vec![0.0; d];
        rmsnorm(&x, &self.norm_head, RMS_EPS, &mut s_byte);
        s_byte
    }

    /// Steps the Left byte encoder on observed `byte` at `state.byte_pos`, packing into `word_pack_buf`.
    pub fn step_left_only(&self, byte: u8, state: &mut ByteWingState) {
        let d = self.d_byte;
        let mut x = vec![0.0; d];
        self.byte_emb.copy_row_to_f32(byte as usize, &mut x);

        let pos = state.byte_pos;
        for (i, blk) in self.left.iter().enumerate() {
            blk.forward_step(
                &mut x,
                &mut state.left_caches[i],
                pos,
                self.h_byte,
                self.rope_base,
            );
        }

        if state.word_byte_slot < MAX_B_PER_WORD {
            let off = state.word_byte_slot * d;
            state.word_pack_buf[off..off + d].copy_from_slice(&x);
        }
        state.word_byte_slot += 1;
        state.last_x_byte_left.copy_from_slice(&x);
        state.push_hist_byte(byte as u16);
        state.byte_pos = state.byte_pos.wrapping_add(1);
    }

    /// Packs `state.word_pack_buf` into `w_left = rmsnorm(w_word_pack * word_pack_buf, norm_word_left, 1e-6)`
    /// and resets `word_pack_buf` and `word_byte_slot` to `0`.
    pub fn pack_completed_word(&self, state: &mut ByteWingState) -> Vec<f32> {
        let d = self.d_byte;
        let mut raw = vec![0.0; d];
        self.w_word_pack.gemv(&state.word_pack_buf, &mut raw);
        let mut w_left = vec![0.0; d];
        rmsnorm(&raw, &self.norm_word_left, RMS_EPS, &mut w_left);
        state.word_pack_buf.fill(0.0);
        state.word_byte_slot = 0;
        w_left
    }

    /// Exact hierarchical full-rank `16 x 16` UTF-8 DFA log-probabilities (`k_g02_nibble_dfa_logprobs256_f32`).
    pub fn nibble_dfa_logprobs256(
        &self,
        s_byte: &[f32],
        dfa_state: u8,
        dfa_penalty: f32,
        zbt: &ZbtState,
        out_logp256: &mut [f32; 256],
    ) {
        let mut l_hi = [0.0f32; 16];
        let mut l_lo_all = [0.0f32; 256];
        self.w_hi.gemv(s_byte, &mut l_hi);
        self.w_lo.gemv(s_byte, &mut l_lo_all);
        zbt.apply_nibble_delta(s_byte, &mut l_hi, &mut l_lo_all);

        let mut valid_hi = [false; 16];
        for h in 0..16 {
            valid_hi[h] = utf8_dfa_valid_hi(dfa_state, h);
            if dfa_penalty > 0.0 && !valid_hi[h] {
                l_hi[h] -= dfa_penalty;
            }
        }
        let logp_hi = log_softmax_16(&l_hi);

        for h in 0..16 {
            let any_lo_valid = valid_hi[h];
            let mut l_lo = [0.0f32; 16];
            l_lo.copy_from_slice(&l_lo_all[h * 16..(h + 1) * 16]);
            if dfa_penalty > 0.0 && any_lo_valid {
                for (l, val) in l_lo.iter_mut().enumerate() {
                    let b = ((h << 4) | l) as u8;
                    if !UTF8_DFA.is_valid(dfa_state, b) {
                        *val -= dfa_penalty;
                    }
                }
            }
            let logp_lo = log_softmax_16(&l_lo);
            for l in 0..16 {
                out_logp256[(h << 4) | l] = logp_hi[h] + logp_lo[l];
            }
        }
    }
}
