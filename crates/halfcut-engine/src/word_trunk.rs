//! `WordTrunk`: `Spin-VO-RoPE` Prelude/Coda, Looped Core with 4-expert fixed-capacity
//! shared memory bank (Fast/Slow MES-KV + Fast/Slow Delta), `GOPA` Spin(4) multi-mode head,
//! and `ARL` adaptive early-exit router.

use halfcut_dfa::MAX_B_PER_WORD;
use halfcut_format::{Galois03aArchSpec, HcptBundle, TensorRecord};
use halfcut_tensor::{
    WeightMatrix, axpy_inplace, dot_f32, relu2_inplace, rmsnorm, softmax_inplace, sphere2_project,
    spin_vo_rope_inplace, spin4_apply_block,
};

use crate::helpers::{
    RMS_EPS, Rng64, load_mat, load_vec, push_mat, push_vec, ring_swa_attend, sigmoid,
};
use crate::state::{
    MAX_LOOP_EMBS, MEM_HEAD_DIM, MEM_KV_SLOTS, NUM_MEM_EXPERTS, RingKvCache, TrunkMemoryBank,
    WordTrunkState,
};

#[derive(Clone, Debug)]
pub struct SpinSwaBlock {
    pub norm1: Vec<f32>,
    pub w_qkv: WeightMatrix,
    pub w_omega: WeightMatrix,
    pub w_o: WeightMatrix,
    pub norm2: Vec<f32>,
    pub w_up: WeightMatrix,
    pub w_down: WeightMatrix,
}

impl SpinSwaBlock {
    fn new_random(d: usize, f: usize, rng: &mut Rng64) -> Self {
        let s = 1.0 / (d as f32).sqrt();
        let sf = 1.0 / (f as f32).sqrt();
        Self {
            norm1: vec![1.0; d],
            w_qkv: rng.rand_matrix(3 * d, d, s),
            w_omega: rng.rand_matrix(2 * d, d, s * 0.15),
            w_o: rng.rand_matrix(d, d, s * 0.5),
            norm2: vec![1.0; d],
            w_up: rng.rand_matrix(f, d, s),
            w_down: rng.rand_matrix(d, f, sf * 0.5),
        }
    }

    fn from_hcpt(bundle: &HcptBundle, prefix: &str, d: usize, f: usize) -> Result<Self, String> {
        Ok(Self {
            norm1: load_vec(bundle, &format!("{prefix}.norm1"), d)?,
            w_qkv: load_mat(bundle, &format!("{prefix}.w_qkv"), 3 * d, d)?,
            w_omega: load_mat(bundle, &format!("{prefix}.w_omega"), 2 * d, d)?,
            w_o: load_mat(bundle, &format!("{prefix}.w_o"), d, d)?,
            norm2: load_vec(bundle, &format!("{prefix}.norm2"), d)?,
            w_up: load_mat(bundle, &format!("{prefix}.w_up"), f, d)?,
            w_down: load_mat(bundle, &format!("{prefix}.w_down"), d, f)?,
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
        push_mat(tensors, format!("{prefix}.w_omega"), &self.w_omega);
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
        write_cache: bool,
    ) {
        let d = x.len();
        let hd = d / num_heads;
        let mut h = vec![0.0; d];
        rmsnorm(x, &self.norm1, RMS_EPS, &mut h);

        let mut qkv = vec![0.0; 3 * d];
        self.w_qkv.gemv(&h, &mut qkv);
        let mut omega = vec![0.0; 2 * d];
        self.w_omega.gemv(&h, &mut omega);

        let (q_slice, kv_slice) = qkv.split_at_mut(d);
        let (k_slice, v_slice) = kv_slice.split_at_mut(d);

        spin_vo_rope_inplace(q_slice, hd, &omega, pos, rope_base);
        spin_vo_rope_inplace(k_slice, hd, &omega, pos, rope_base);
        spin_vo_rope_inplace(v_slice, hd, &omega, pos, rope_base);

        if write_cache {
            cache.push(k_slice, v_slice, pos);
        }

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
pub struct CoreBlock {
    pub norm1: Vec<f32>,
    pub w_qkv: WeightMatrix,
    pub w_omega: WeightMatrix,
    pub w_o_swa: WeightMatrix,
    pub w_q_mem: WeightMatrix,
    pub w_k_mem: WeightMatrix,
    pub w_v_mem: WeightMatrix,
    pub theta_qaks: Vec<f32>,
    pub w_router: WeightMatrix,
    pub w_write_gate: WeightMatrix,
    pub w_o_mem: WeightMatrix,
    pub norm2: Vec<f32>,
    pub w_up: WeightMatrix,
    pub w_down: WeightMatrix,
}

impl CoreBlock {
    fn new_random(spec: &Galois03aArchSpec, rng: &mut Rng64) -> Self {
        let d = spec.d_trunk as usize;
        let hm = (spec.h_mem as usize).max(1);
        let d_mem = hm * MEM_HEAD_DIM;
        let f = spec.ffn_core as usize;
        let s = 1.0 / (d as f32).sqrt();
        let sm = 1.0 / (d_mem as f32).sqrt();
        let sf = 1.0 / (f as f32).sqrt();
        Self {
            norm1: vec![1.0; d],
            w_qkv: rng.rand_matrix(3 * d, d, s),
            w_omega: rng.rand_matrix(2 * d, d, s * 0.15),
            w_o_swa: rng.rand_matrix(d, d, s * 0.5),
            w_q_mem: rng.rand_matrix(d_mem, d, s * 0.5),
            w_k_mem: rng.rand_matrix(d_mem, d, s * 0.5),
            w_v_mem: rng.rand_matrix(d_mem, d, s * 0.5),
            theta_qaks: rng.rand_vec(hm, 0.1),
            w_router: rng.rand_matrix(NUM_MEM_EXPERTS, d, s * 0.25),
            w_write_gate: rng.rand_matrix(hm, d, s * 0.25),
            w_o_mem: rng.rand_matrix(d, d_mem, sm * 0.5),
            norm2: vec![1.0; d],
            w_up: rng.rand_matrix(f, d, s),
            w_down: rng.rand_matrix(d, f, sf * 0.5),
        }
    }

    fn from_hcpt(
        bundle: &HcptBundle,
        prefix: &str,
        spec: &Galois03aArchSpec,
    ) -> Result<Self, String> {
        let d = spec.d_trunk as usize;
        let hm = (spec.h_mem as usize).max(1);
        let d_mem = hm * MEM_HEAD_DIM;
        let f = spec.ffn_core as usize;
        Ok(Self {
            norm1: load_vec(bundle, &format!("{prefix}.norm1"), d)?,
            w_qkv: load_mat(bundle, &format!("{prefix}.w_qkv"), 3 * d, d)?,
            w_omega: load_mat(bundle, &format!("{prefix}.w_omega"), 2 * d, d)?,
            w_o_swa: load_mat(bundle, &format!("{prefix}.w_o_swa"), d, d)?,
            w_q_mem: load_mat(bundle, &format!("{prefix}.w_q_mem"), d_mem, d)?,
            w_k_mem: load_mat(bundle, &format!("{prefix}.w_k_mem"), d_mem, d)?,
            w_v_mem: load_mat(bundle, &format!("{prefix}.w_v_mem"), d_mem, d)?,
            theta_qaks: load_vec(bundle, &format!("{prefix}.theta_qaks"), hm)?,
            w_router: load_mat(bundle, &format!("{prefix}.w_router"), NUM_MEM_EXPERTS, d)?,
            w_write_gate: load_mat(bundle, &format!("{prefix}.w_write_gate"), hm, d)?,
            w_o_mem: load_mat(bundle, &format!("{prefix}.w_o_mem"), d, d_mem)?,
            norm2: load_vec(bundle, &format!("{prefix}.norm2"), d)?,
            w_up: load_mat(bundle, &format!("{prefix}.w_up"), f, d)?,
            w_down: load_mat(bundle, &format!("{prefix}.w_down"), d, f)?,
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
        push_mat(tensors, format!("{prefix}.w_omega"), &self.w_omega);
        push_mat(tensors, format!("{prefix}.w_o_swa"), &self.w_o_swa);
        push_mat(tensors, format!("{prefix}.w_q_mem"), &self.w_q_mem);
        push_mat(tensors, format!("{prefix}.w_k_mem"), &self.w_k_mem);
        push_mat(tensors, format!("{prefix}.w_v_mem"), &self.w_v_mem);
        push_vec(
            tensors,
            format!("{prefix}.theta_qaks"),
            vec![self.theta_qaks.len()],
            &self.theta_qaks,
        );
        push_mat(tensors, format!("{prefix}.w_router"), &self.w_router);
        push_mat(tensors, format!("{prefix}.w_write_gate"), &self.w_write_gate);
        push_mat(tensors, format!("{prefix}.w_o_mem"), &self.w_o_mem);
        push_vec(
            tensors,
            format!("{prefix}.norm2"),
            vec![self.norm2.len()],
            &self.norm2,
        );
        push_mat(tensors, format!("{prefix}.w_up"), &self.w_up);
        push_mat(tensors, format!("{prefix}.w_down"), &self.w_down);
    }

    #[allow(clippy::too_many_arguments)]
    fn forward_step(
        &self,
        x: &mut [f32],
        cache: &mut RingKvCache,
        mem: &mut TrunkMemoryBank,
        router_bal_bias: &[f32],
        beta_write_slice: &[f32],
        pos: usize,
        num_heads: usize,
        rope_base: f32,
        write_state: bool,
    ) {
        let d = x.len();
        let hd = d / num_heads;
        let mut h = vec![0.0; d];
        rmsnorm(x, &self.norm1, RMS_EPS, &mut h);

        let mut qkv = vec![0.0; 3 * d];
        self.w_qkv.gemv(&h, &mut qkv);
        let mut omega = vec![0.0; 2 * d];
        self.w_omega.gemv(&h, &mut omega);
        let (q_s, kv_s) = qkv.split_at_mut(d);
        let (k_s, v_s) = kv_s.split_at_mut(d);
        spin_vo_rope_inplace(q_s, hd, &omega, pos, rope_base);
        spin_vo_rope_inplace(k_s, hd, &omega, pos, rope_base);
        spin_vo_rope_inplace(v_s, hd, &omega, pos, rope_base);
        if write_state {
            cache.push(k_s, v_s, pos);
        }
        let mut attn = vec![0.0; d];
        ring_swa_attend(q_s, &cache.k, &cache.v, cache.len, d, num_heads, &mut attn);
        let mut attn_o = vec![0.0; d];
        self.w_o_swa.gemv(&attn, &mut attn_o);

        let hm = mem.h_mem;
        let mhd = mem.mem_hd;
        let d_mem = hm * mhd;
        let mut q_m = vec![0.0; d_mem];
        let mut k_m = vec![0.0; d_mem];
        let mut v_m = vec![0.0; d_mem];
        self.w_q_mem.gemv(&h, &mut q_m);
        self.w_k_mem.gemv(&h, &mut k_m);
        self.w_v_mem.gemv(&h, &mut v_m);

        let scale = 1.0 / (mhd as f32).sqrt();

        for hi in 0..hm {
            let off = hi * mhd;
            let kn = (dot_f32(&k_m[off..off + mhd], &k_m[off..off + mhd]) + 1e-6).sqrt();
            let th = self.theta_qaks[hi % self.theta_qaks.len()].cos() * 0.5 + 0.5;
            for i in 0..mhd {
                k_m[off + i] /= kn;
                q_m[off + i] *= th + 0.5;
            }
        }

        let mut r_logits = [0.0f32; NUM_MEM_EXPERTS];
        self.w_router.gemv(&h, &mut r_logits);
        for (e, rl) in r_logits.iter_mut().enumerate() {
            *rl += router_bal_bias.get(e).copied().unwrap_or(0.0);
        }
        softmax_inplace(&mut r_logits);

        let mut wg_raw = vec![0.0f32; hm];
        self.w_write_gate.gemv(&h, &mut wg_raw);

        let mut e_fast_kv = vec![0.0; d_mem];
        let mut e_slow_kv = vec![0.0; d_mem];
        let mut e_fast_delta = vec![0.0; d_mem];
        let mut e_slow_delta = vec![0.0; d_mem];
        let mut scores = [0.0f32; MEM_KV_SLOTS];

        for hi in 0..hm {
            let h_off = hi * mhd;
            let q_h = &q_m[h_off..h_off + mhd];
            for (s, sc) in scores.iter_mut().enumerate() {
                let off = (hi * MEM_KV_SLOTS + s) * mhd;
                *sc = dot_f32(q_h, &mem.fast_kv_k[off..off + mhd]) * scale;
            }
            softmax_inplace(&mut scores);
            for (s, &w) in scores.iter().enumerate() {
                let off = (hi * MEM_KV_SLOTS + s) * mhd;
                for i in 0..mhd {
                    e_fast_kv[h_off + i] += w * mem.fast_kv_v[off + i];
                }
            }
            for (s, sc) in scores.iter_mut().enumerate() {
                let off = (hi * MEM_KV_SLOTS + s) * mhd;
                *sc = dot_f32(q_h, &mem.slow_kv_k[off..off + mhd]) * scale;
            }
            softmax_inplace(&mut scores);
            for (s, &w) in scores.iter().enumerate() {
                let off = (hi * MEM_KV_SLOTS + s) * mhd;
                for i in 0..mhd {
                    e_slow_kv[h_off + i] += w * mem.slow_kv_v[off + i];
                }
            }
            let mat_off = hi * mhd * mhd;
            for r in 0..mhd {
                let row = &mem.fast_delta[mat_off + r * mhd..mat_off + (r + 1) * mhd];
                e_fast_delta[h_off + r] = dot_f32(row, q_h);
            }
            for r in 0..mhd {
                let row = &mem.slow_delta[mat_off + r * mhd..mat_off + (r + 1) * mhd];
                e_slow_delta[h_off + r] = dot_f32(row, q_h);
            }
        }

        let mut mem_mix = vec![0.0; d_mem];
        axpy_inplace(&mut mem_mix, &e_fast_kv, r_logits[0]);
        axpy_inplace(&mut mem_mix, &e_slow_kv, r_logits[1]);
        axpy_inplace(&mut mem_mix, &e_fast_delta, r_logits[2]);
        axpy_inplace(&mut mem_mix, &e_slow_delta, r_logits[3]);

        if write_state {
            let fs = mem.fast_write_slot;
            let ss = mem.slow_write_slot;
            for hi in 0..hm {
                let wg = wg_raw[hi];
                let b0 = sigmoid(wg + beta_write_slice.first().copied().unwrap_or(0.0));
                let b1 = sigmoid(wg + beta_write_slice.get(1).copied().unwrap_or(0.0)) * 0.25;
                let b2 = sigmoid(wg + beta_write_slice.get(2).copied().unwrap_or(0.0)) * 0.2;
                let b3 = sigmoid(wg + beta_write_slice.get(3).copied().unwrap_or(0.0)) * 0.05;

                let h_off = hi * mhd;
                let f_off = (hi * MEM_KV_SLOTS + fs) * mhd;
                let s_off = (hi * MEM_KV_SLOTS + ss) * mhd;
                for i in 0..mhd {
                    mem.fast_kv_k[f_off + i] =
                        (1.0 - b0) * mem.fast_kv_k[f_off + i] + b0 * k_m[h_off + i];
                    mem.fast_kv_v[f_off + i] =
                        (1.0 - b0) * mem.fast_kv_v[f_off + i] + b0 * v_m[h_off + i];
                    mem.slow_kv_k[s_off + i] =
                        (1.0 - b1) * mem.slow_kv_k[s_off + i] + b1 * k_m[h_off + i];
                    mem.slow_kv_v[s_off + i] =
                        (1.0 - b1) * mem.slow_kv_v[s_off + i] + b1 * v_m[h_off + i];
                }
                let mat_off = hi * mhd * mhd;
                let k_h = &k_m[h_off..h_off + mhd];
                let v_h = &v_m[h_off..h_off + mhd];
                for r in 0..mhd {
                    let row_f = &mut mem.fast_delta[mat_off + r * mhd..mat_off + (r + 1) * mhd];
                    let err_f = v_h[r] - dot_f32(row_f, k_h);
                    for c in 0..mhd {
                        row_f[c] = (1.0 - b2 * 0.1) * row_f[c] + b2 * err_f * k_h[c];
                    }
                    let row_s = &mut mem.slow_delta[mat_off + r * mhd..mat_off + (r + 1) * mhd];
                    let err_s = v_h[r] - dot_f32(row_s, k_h);
                    for c in 0..mhd {
                        row_s[c] = (1.0 - b3 * 0.05) * row_s[c] + b3 * err_s * k_h[c];
                    }
                }
            }
            mem.fast_write_slot = (fs + 1) % MEM_KV_SLOTS;
            mem.slow_write_slot = (ss + 1) % MEM_KV_SLOTS;
        }

        let mut mem_o = vec![0.0; d];
        self.w_o_mem.gemv(&mem_mix, &mut mem_o);

        axpy_inplace(x, &attn_o, 1.0);
        axpy_inplace(x, &mem_o, 1.0);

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
pub struct GopaHead {
    pub k_hyp: usize,
    pub n_blocks: usize,
    pub w_op: WeightMatrix,
    pub gamma: Vec<f32>,
    pub w_pi: WeightMatrix,
    pub w_ver: WeightMatrix,
    pub g_op_mix: Vec<f32>,
}

impl GopaHead {
    fn new_random(spec: &Galois03aArchSpec, rng: &mut Rng64) -> Self {
        let d = spec.d_trunk as usize;
        let k = spec.k_hyp as usize;
        let nb = (d / 4).max(1);
        let s = 1.0 / (d as f32).sqrt();
        Self {
            k_hyp: k,
            n_blocks: nb,
            w_op: rng.rand_matrix(k * 10 * nb, d, s * 0.25),
            gamma: vec![1.0; k * nb],
            w_pi: rng.rand_matrix(k, d, s),
            w_ver: rng.rand_matrix(d, d, s * 0.5),
            g_op_mix: vec![0.5],
        }
    }

    fn from_hcpt(bundle: &HcptBundle, spec: &Galois03aArchSpec) -> Result<Self, String> {
        let d = spec.d_trunk as usize;
        let k = spec.k_hyp as usize;
        let nb = (d / 4).max(1);
        Ok(Self {
            k_hyp: k,
            n_blocks: nb,
            w_op: load_mat(bundle, "tr.op_head.w_op", k * 10 * nb, d)?,
            gamma: load_vec(bundle, "tr.op_head.gamma", k * nb)?,
            w_pi: load_mat(bundle, "tr.op_head.w_pi", k, d)?,
            w_ver: load_mat(bundle, "tr.op_head.w_ver", d, d)?,
            g_op_mix: load_vec(bundle, "tr.g_op_mix", 1)?,
        })
    }

    fn save_hcpt(&self, tensors: &mut Vec<TensorRecord>) {
        push_mat(tensors, "tr.op_head.w_op", &self.w_op);
        push_vec(
            tensors,
            "tr.op_head.gamma",
            vec![self.gamma.len()],
            &self.gamma,
        );
        push_mat(tensors, "tr.op_head.w_pi", &self.w_pi);
        push_mat(tensors, "tr.op_head.w_ver", &self.w_ver);
        push_vec(tensors, "tr.g_op_mix", vec![1], &self.g_op_mix);
    }

    pub fn compute_modes(&self, z: &[f32]) -> (Vec<Vec<f32>>, Vec<f32>) {
        let d = z.len();
        let mut op_raw = vec![0.0; self.k_hyp * 10 * self.n_blocks];
        self.w_op.gemv(z, &mut op_raw);

        let mut pi_logits = vec![0.0; self.k_hyp];
        self.w_pi.gemv(z, &mut pi_logits);
        softmax_inplace(&mut pi_logits);

        let mix = sigmoid(self.g_op_mix[0]);
        let mut modes = Vec::with_capacity(self.k_hyp);
        let mut ver = vec![0.0; d];

        for k in 0..self.k_hyp {
            let mut mk_raw = vec![0.0; d];
            let k_off = k * 10 * self.n_blocks;
            for b in 0..self.n_blocks {
                let d_off = b * 4;
                if d_off + 4 <= d {
                    let p_off = k_off + b * 10;
                    let q_in = [z[d_off], z[d_off + 1], z[d_off + 2], z[d_off + 3]];
                    let omega_l = [op_raw[p_off], op_raw[p_off + 1], op_raw[p_off + 2]];
                    let omega_r = [op_raw[p_off + 3], op_raw[p_off + 4], op_raw[p_off + 5]];
                    let dv = &op_raw[p_off + 6..p_off + 10];
                    let g = self.gamma[k * self.n_blocks + b];
                    let rot = spin4_apply_block(&q_in, &omega_l, &omega_r);
                    for i in 0..4 {
                        mk_raw[d_off + i] = q_in[i] * (1.0 - mix) + (rot[i] + g * dv[i]) * mix;
                    }
                }
            }
            let mut mk = vec![0.0; d];
            sphere2_project(&mk_raw, &mut mk);
            self.w_ver.gemv(&mk, &mut ver);
            axpy_inplace(&mut mk, &ver, 0.25);
            modes.push(mk);
        }
        (modes, pi_logits)
    }
}

#[derive(Clone, Debug)]
pub struct ArlRouter {
    pub w_bridge_down: WeightMatrix,
    pub w_bridge_up: WeightMatrix,
    pub w_commit_p: WeightMatrix,
    pub w_commit_delta: WeightMatrix,
    pub b_commit: Vec<f32>,
    pub w_route_z: WeightMatrix,
    pub w_route_gap: WeightMatrix,
    pub scale_route_gap: Vec<f32>,
    pub bias_route: Vec<f32>,
}

impl ArlRouter {
    fn new_random(spec: &Galois03aArchSpec, rng: &mut Rng64) -> Self {
        let d = spec.d_trunk as usize;
        let rb = (spec.arl_r_bridge as usize).max(1);
        let s = 1.0 / (d as f32).sqrt();
        let srb = 1.0 / (rb as f32).sqrt();
        Self {
            w_bridge_down: rng.rand_matrix(rb, d, s),
            w_bridge_up: rng.rand_matrix(d, rb, srb * 0.5),
            w_commit_p: rng.rand_matrix(MAX_LOOP_EMBS, d, s * 0.25),
            w_commit_delta: rng.rand_matrix(MAX_LOOP_EMBS, d, s * 0.25),
            b_commit: vec![0.0; MAX_LOOP_EMBS],
            w_route_z: rng.rand_matrix(MAX_LOOP_EMBS, d, s * 0.25),
            w_route_gap: rng.rand_matrix(MAX_LOOP_EMBS, d, s * 0.25),
            scale_route_gap: vec![1.0; MAX_LOOP_EMBS],
            bias_route: vec![0.0; MAX_LOOP_EMBS],
        }
    }

    fn from_hcpt(bundle: &HcptBundle, spec: &Galois03aArchSpec) -> Result<Self, String> {
        let d = spec.d_trunk as usize;
        let rb = (spec.arl_r_bridge as usize).max(1);
        Ok(Self {
            w_bridge_down: load_mat(bundle, "tr.arl.w_bridge_down", rb, d)?,
            w_bridge_up: load_mat(bundle, "tr.arl.w_bridge_up", d, rb)?,
            w_commit_p: load_mat(bundle, "tr.arl.w_commit_p", MAX_LOOP_EMBS, d)?,
            w_commit_delta: load_mat(bundle, "tr.arl.w_commit_delta", MAX_LOOP_EMBS, d)?,
            b_commit: load_vec(bundle, "tr.arl.b_commit", MAX_LOOP_EMBS)?,
            w_route_z: load_mat(bundle, "tr.arl.w_route_z", MAX_LOOP_EMBS, d)?,
            w_route_gap: load_mat(bundle, "tr.arl.w_route_gap", MAX_LOOP_EMBS, d)?,
            scale_route_gap: load_vec(bundle, "tr.arl.scale_route_gap", MAX_LOOP_EMBS)?,
            bias_route: load_vec(bundle, "tr.arl.bias_route", MAX_LOOP_EMBS)?,
        })
    }

    fn save_hcpt(&self, tensors: &mut Vec<TensorRecord>) {
        push_mat(tensors, "tr.arl.w_bridge_down", &self.w_bridge_down);
        push_mat(tensors, "tr.arl.w_bridge_up", &self.w_bridge_up);
        push_mat(tensors, "tr.arl.w_commit_p", &self.w_commit_p);
        push_mat(tensors, "tr.arl.w_commit_delta", &self.w_commit_delta);
        push_vec(
            tensors,
            "tr.arl.b_commit",
            vec![self.b_commit.len()],
            &self.b_commit,
        );
        push_mat(tensors, "tr.arl.w_route_z", &self.w_route_z);
        push_mat(tensors, "tr.arl.w_route_gap", &self.w_route_gap);
        push_vec(
            tensors,
            "tr.arl.scale_route_gap",
            vec![self.scale_route_gap.len()],
            &self.scale_route_gap,
        );
        push_vec(
            tensors,
            "tr.arl.bias_route",
            vec![self.bias_route.len()],
            &self.bias_route,
        );
    }

    fn bridge_step(&self, z: &[f32], delta: &[f32], out: &mut [f32]) {
        let rb = self.w_bridge_down.rows();
        let mut mid = vec![0.0; rb];
        self.w_bridge_down.gemv(z, &mut mid);
        let mut mid_d = vec![0.0; rb];
        self.w_bridge_down.gemv(delta, &mut mid_d);
        axpy_inplace(&mut mid, &mid_d, 0.5);
        relu2_inplace(&mut mid);
        self.w_bridge_up.gemv(&mid, out);
    }

    fn commit_prob(&self, z: &[f32], delta: &[f32], loop_idx: usize) -> f32 {
        let idx = loop_idx.min(MAX_LOOP_EMBS - 1);
        let mut cp = [0.0f32; MAX_LOOP_EMBS];
        let mut cd = [0.0f32; MAX_LOOP_EMBS];
        let mut rz = [0.0f32; MAX_LOOP_EMBS];
        let mut rg = [0.0f32; MAX_LOOP_EMBS];
        self.w_commit_p.gemv(z, &mut cp);
        self.w_commit_delta.gemv(delta, &mut cd);
        self.w_route_z.gemv(z, &mut rz);
        self.w_route_gap.gemv(delta, &mut rg);
        let gap = rz[idx] + rg[idx] * self.scale_route_gap[idx];
        sigmoid(cp[idx] + cd[idx] + self.b_commit[idx] + gap + self.bias_route[idx])
    }
}

#[derive(Clone, Debug)]
pub struct TrunkOutput {
    pub modes: Vec<Vec<f32>>,
    pub mode_probs: Vec<f32>,
    pub primary_z: Vec<f32>,
    pub loops_used: usize,
    pub word_to_byte_slots: Vec<f32>,
    pub byte_ctx: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct WordTrunk {
    pub d_trunk: usize,
    pub d_byte: usize,
    pub h_trunk: usize,
    pub arl_r_max: usize,
    pub rope_base: f32,

    pub w_word_in: WeightMatrix,
    pub z_bos_raw: Vec<f32>,
    pub prelude: Vec<SpinSwaBlock>,
    pub core: Vec<CoreBlock>,
    pub loop_emb: Vec<f32>,
    pub beta_write: Vec<f32>,
    pub lambda_loop: Vec<f32>,
    pub alpha_loop: Vec<f32>,
    pub router_bal_bias: Vec<f32>,
    pub coda: Vec<SpinSwaBlock>,
    pub norm_out: Vec<f32>,
    pub op_head: GopaHead,
    pub w_word_to_byte_slots: WeightMatrix,
    pub w_to_byte_ctx: WeightMatrix,
    pub arl: ArlRouter,
}

impl WordTrunk {
    pub fn new_random(spec: &Galois03aArchSpec, rng: &mut Rng64) -> Self {
        let d = spec.d_trunk as usize;
        let db = spec.d_byte as usize;
        let f_outer = spec.ffn_outer as usize;
        let s = 1.0 / (d as f32).sqrt();
        let sb = 1.0 / (db as f32).sqrt();

        let prelude = (0..spec.n_prelude)
            .map(|_| SpinSwaBlock::new_random(d, f_outer, rng))
            .collect();
        let core = (0..spec.n_core)
            .map(|_| CoreBlock::new_random(spec, rng))
            .collect();
        let coda = (0..spec.n_coda)
            .map(|_| SpinSwaBlock::new_random(d, f_outer, rng))
            .collect();

        Self {
            d_trunk: d,
            d_byte: db,
            h_trunk: spec.h_trunk as usize,
            arl_r_max: (spec.arl_r_max as usize).max(1),
            rope_base: spec.rope_base,

            w_word_in: rng.rand_matrix(d, db, sb),
            z_bos_raw: rng.rand_vec(d, s),
            prelude,
            core,
            loop_emb: rng.rand_vec(MAX_LOOP_EMBS * d, 0.05),
            beta_write: vec![0.0; MAX_LOOP_EMBS * NUM_MEM_EXPERTS],
            lambda_loop: vec![0.5; MAX_LOOP_EMBS],
            alpha_loop: vec![0.5; MAX_LOOP_EMBS],
            router_bal_bias: vec![0.0; (spec.n_core as usize) * NUM_MEM_EXPERTS],
            coda,
            norm_out: vec![1.0; d],
            op_head: GopaHead::new_random(spec, rng),
            w_word_to_byte_slots: rng.rand_matrix(MAX_B_PER_WORD * db, d, s * 0.5),
            w_to_byte_ctx: rng.rand_matrix(db, d, s * 0.5),
            arl: ArlRouter::new_random(spec, rng),
        }
    }

    pub fn from_hcpt(bundle: &HcptBundle) -> Result<Self, String> {
        let spec = &bundle.spec;
        let d = spec.d_trunk as usize;
        let db = spec.d_byte as usize;
        let h = spec.h_trunk as usize;
        let f_outer = spec.ffn_outer as usize;

        let mut prelude = Vec::with_capacity(spec.n_prelude as usize);
        for i in 0..spec.n_prelude {
            prelude.push(SpinSwaBlock::from_hcpt(
                bundle,
                &format!("tr.prelude.{i}"),
                d,
                f_outer,
            )?);
        }
        let mut core = Vec::with_capacity(spec.n_core as usize);
        for i in 0..spec.n_core {
            core.push(CoreBlock::from_hcpt(bundle, &format!("tr.core.{i}"), spec)?);
        }
        let mut coda = Vec::with_capacity(spec.n_coda as usize);
        for i in 0..spec.n_coda {
            coda.push(SpinSwaBlock::from_hcpt(
                bundle,
                &format!("tr.coda.{i}"),
                d,
                f_outer,
            )?);
        }

        Ok(Self {
            d_trunk: d,
            d_byte: db,
            h_trunk: h,
            arl_r_max: (spec.arl_r_max as usize).max(1),
            rope_base: spec.rope_base,

            w_word_in: load_mat(bundle, "tr.w_word_in", d, db)?,
            z_bos_raw: load_vec(bundle, "tr.z_bos_raw", d)?,
            prelude,
            core,
            loop_emb: load_vec(bundle, "tr.loop_emb", MAX_LOOP_EMBS * d)?,
            beta_write: load_vec(bundle, "tr.beta_write", MAX_LOOP_EMBS * NUM_MEM_EXPERTS)?,
            lambda_loop: load_vec(bundle, "tr.lambda_loop", MAX_LOOP_EMBS)?,
            alpha_loop: load_vec(bundle, "tr.alpha_loop", MAX_LOOP_EMBS)?,
            router_bal_bias: load_vec(
                bundle,
                "tr.router_bal_bias",
                (spec.n_core as usize) * NUM_MEM_EXPERTS,
            )?,
            coda,
            norm_out: load_vec(bundle, "tr.norm_out", d)?,
            op_head: GopaHead::from_hcpt(bundle, spec)?,
            w_word_to_byte_slots: load_mat(
                bundle,
                "tr.w_word_to_byte_slots",
                MAX_B_PER_WORD * db,
                d,
            )?,
            w_to_byte_ctx: load_mat(bundle, "tr.w_to_byte_ctx", db, d)?,
            arl: ArlRouter::from_hcpt(bundle, spec)?,
        })
    }

    pub fn save_hcpt(&self, tensors: &mut Vec<TensorRecord>) {
        push_mat(tensors, "tr.w_word_in", &self.w_word_in);
        push_vec(
            tensors,
            "tr.z_bos_raw",
            vec![self.z_bos_raw.len()],
            &self.z_bos_raw,
        );
        for (i, blk) in self.prelude.iter().enumerate() {
            blk.save_hcpt(tensors, &format!("tr.prelude.{i}"));
        }
        for (i, blk) in self.core.iter().enumerate() {
            blk.save_hcpt(tensors, &format!("tr.core.{i}"));
        }
        push_vec(
            tensors,
            "tr.loop_emb",
            vec![MAX_LOOP_EMBS, self.d_trunk],
            &self.loop_emb,
        );
        push_vec(
            tensors,
            "tr.beta_write",
            vec![MAX_LOOP_EMBS, NUM_MEM_EXPERTS],
            &self.beta_write,
        );
        push_vec(
            tensors,
            "tr.lambda_loop",
            vec![self.lambda_loop.len()],
            &self.lambda_loop,
        );
        push_vec(
            tensors,
            "tr.alpha_loop",
            vec![self.alpha_loop.len()],
            &self.alpha_loop,
        );
        push_vec(
            tensors,
            "tr.router_bal_bias",
            vec![self.core.len(), NUM_MEM_EXPERTS],
            &self.router_bal_bias,
        );
        for (i, blk) in self.coda.iter().enumerate() {
            blk.save_hcpt(tensors, &format!("tr.coda.{i}"));
        }
        push_vec(
            tensors,
            "tr.norm_out",
            vec![self.norm_out.len()],
            &self.norm_out,
        );
        self.op_head.save_hcpt(tensors);
        push_mat(tensors, "tr.w_word_to_byte_slots", &self.w_word_to_byte_slots);
        push_mat(tensors, "tr.w_to_byte_ctx", &self.w_to_byte_ctx);
        self.arl.save_hcpt(tensors);
    }

    pub fn forward_word(
        &self,
        word_vec: &[f32],
        state: &mut WordTrunkState,
        arl_tau: f32,
        write_state: bool,
    ) -> TrunkOutput {
        let d = self.d_trunk;
        let mut x_raw = vec![0.0; d];
        self.w_word_in.gemv(word_vec, &mut x_raw);
        let mut x = vec![0.0; d];
        sphere2_project(&x_raw, &mut x);

        let pos = state.word_pos;
        for (i, blk) in self.prelude.iter().enumerate() {
            blk.forward_step(
                &mut x,
                &mut state.prelude_caches[i],
                pos,
                self.h_trunk,
                self.rope_base,
                write_state,
            );
        }

        let mut z = x.clone();
        let mut delta = vec![0.0; d];
        let mut bridge_out = vec![0.0; d];
        let mut loops_used = 0usize;

        for loop_idx in 0..self.arl_r_max {
            loops_used = loop_idx + 1;
            let le_idx = loop_idx.min(MAX_LOOP_EMBS - 1);
            let le_off = le_idx * d;
            let lam = sigmoid(self.lambda_loop[le_idx]);
            let alp = sigmoid(self.alpha_loop[le_idx]);

            let z_before = z.clone();
            axpy_inplace(&mut z, &self.loop_emb[le_off..le_off + d], lam);
            axpy_inplace(&mut z, &state.z_prev, alp * 0.2);

            let is_first = loop_idx == 0;
            let bw_off = le_idx * NUM_MEM_EXPERTS;
            let bw_end = (bw_off + NUM_MEM_EXPERTS).min(self.beta_write.len());
            for (ci, blk) in self.core.iter().enumerate() {
                let rb_off = ci * NUM_MEM_EXPERTS;
                blk.forward_step(
                    &mut z,
                    &mut state.core_caches[ci],
                    &mut state.mem_bank,
                    &self.router_bal_bias[rb_off..rb_off + NUM_MEM_EXPERTS],
                    &self.beta_write[bw_off..bw_end],
                    pos,
                    self.h_trunk,
                    self.rope_base,
                    write_state && is_first,
                );
            }

            for i in 0..d {
                delta[i] = z[i] - z_before[i];
            }
            self.arl.bridge_step(&z, &delta, &mut bridge_out);
            axpy_inplace(&mut z, &bridge_out, 0.25);

            if loop_idx + 1 < self.arl_r_max {
                let p_commit = self.arl.commit_prob(&z, &delta, loop_idx);
                if p_commit >= arl_tau {
                    break;
                }
            }
        }

        for (i, blk) in self.coda.iter().enumerate() {
            blk.forward_step(
                &mut z,
                &mut state.coda_caches[i],
                pos,
                self.h_trunk,
                self.rope_base,
                write_state,
            );
        }

        let mut primary_z = vec![0.0; d];
        rmsnorm(&z, &self.norm_out, RMS_EPS, &mut primary_z);

        if write_state {
            state.z_prev.copy_from_slice(&primary_z);
            state.word_pos = state.word_pos.wrapping_add(1);
        }

        let (modes, mode_probs) = self.op_head.compute_modes(&primary_z);
        let mut word_to_byte_slots = vec![0.0; MAX_B_PER_WORD * self.d_byte];
        self.w_word_to_byte_slots
            .gemv(&primary_z, &mut word_to_byte_slots);
        let mut byte_ctx = vec![0.0; self.d_byte];
        self.w_to_byte_ctx.gemv(&primary_z, &mut byte_ctx);

        TrunkOutput {
            modes,
            mode_probs,
            primary_z,
            loops_used,
            word_to_byte_slots,
            byte_ctx,
        }
    }

    pub fn project_mode_to_byte_ctx(&self, mode_z: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut slots = vec![0.0; MAX_B_PER_WORD * self.d_byte];
        self.w_word_to_byte_slots.gemv(mode_z, &mut slots);
        let mut ctx = vec![0.0; self.d_byte];
        self.w_to_byte_ctx.gemv(mode_z, &mut ctx);
        (slots, ctx)
    }
}
