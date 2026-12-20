//! `WordTrunk`: `Spin-VO-RoPE` (`transport_v = 3`) Prelude/Coda, Looped Core with
//! 2D causal `(word, loop*block)` 4-expert `16x16` matrix memory bank, `ARL` Dual-State
//! Write-on-Ready SiLU bridge & commit gate, and `GOPA` Spin(4) multi-mode operator head
//! (`Galois-03a` 1:1 parity).

use halfcut_dfa::MAX_B_PER_WORD;
use halfcut_format::{Galois03aArchSpec, HcptBundle, TensorRecord};
use halfcut_tensor::{
    WeightMatrix, axpy_inplace, gopa_spin4_op_block, quat_conj_f32, quat_exp_su2_f32, quat_mul_f32,
    quat_normalize_f32, relu2_inplace, rmsnorm, softmax_inplace, sphere2_project,
};

use crate::helpers::{
    RMS_EPS, Rng64, gated_lerp_weight, load_mat, load_vec, push_mat, push_vec, ring_swa_attend,
    sigmoid, silu,
};
use crate::state::{
    CoreLatticeStepState, MAX_LOOP_EMBS, MEM_HEAD_DIM, MEM_MAT_ELEMS, NUM_MEM_EXPERTS, RingKvCache,
    SpinRotorChain, TrunkWordPlan, WordTrunkState,
};

/// Steps `SpinRotorChain` (`use_base_clock = 1, na_scale = 0.25, transport_v = 3`),
/// rotates `(q, k, v)`, pushes `(k, v)` to `cache`, runs causal SWA, and applies `Spin-O` pullback.
#[allow(clippy::too_many_arguments)]
fn spin_vo_rope_step_and_attend(
    q_slice: &mut [f32],
    k_slice: &mut [f32],
    v_slice: &mut [f32],
    omega_raw: &[f32],
    rotors: &mut SpinRotorChain,
    cache: &mut RingKvCache,
    pos: usize,
    out_pull: &mut [f32],
) {
    let num_heads = rotors.num_heads;
    let hd = rotors.head_dim;
    let dim = num_heads * hd;
    let b4 = hd / 4;
    let hd_f = hd as f32;
    let normalize_now = ((pos + 1) & 1023) == 0;

    for h in 0..num_heads {
        for blk in 0..b4 {
            let chain_idx = h * b4 + blk;
            let om_off = chain_idx * 8;
            let raw8 = &omega_raw[om_off..om_off + 8];

            let pair0 = (2 * blk) as f32;
            let pair1 = pair0 + 1.0;
            let theta0 = rotors.rope_base.powf(-2.0 * pair0 / hd_f);
            let theta1 = rotors.rope_base.powf(-2.0 * pair1 / hd_f);

            let g_l = quat_exp_su2_f32(0.5 * (theta1 + theta0), 0.0, 0.0);
            let g_r = quat_exp_su2_f32(0.5 * (theta1 - theta0), 0.0, 0.0);
            let mut q_l = quat_mul_f32(rotors.q_l[chain_idx], g_l);
            let mut q_r = quat_mul_f32(rotors.q_r[chain_idx], g_r);

            let th = (theta0 * theta1).sqrt();
            let fsc = 0.25 * (0.75 * th + 0.85 * th * th * th);
            let e_lx = fsc * raw8[2].tanh();
            let e_ly = fsc * raw8[3].tanh();
            let e_lz = fsc * raw8[4].tanh();
            let e_rx = fsc * raw8[5].tanh();
            let e_ry = fsc * raw8[6].tanh();
            let e_rz = fsc * raw8[7].tanh();

            let h_l = quat_exp_su2_f32(e_lx, e_ly, e_lz);
            let h_r = quat_exp_su2_f32(e_rx, e_ry, e_rz);
            let mut p_l = quat_mul_f32(rotors.p_l[chain_idx], h_l);
            let mut p_r = quat_mul_f32(rotors.p_r[chain_idx], h_r);

            if normalize_now {
                q_l = quat_normalize_f32(q_l);
                q_r = quat_normalize_f32(q_r);
                p_l = quat_normalize_f32(p_l);
                p_r = quat_normalize_f32(p_r);
            }

            rotors.q_l[chain_idx] = q_l;
            rotors.q_r[chain_idx] = q_r;
            rotors.p_l[chain_idx] = p_l;
            rotors.p_r[chain_idx] = p_r;

            let q_r_c = quat_conj_f32(q_r);
            let p_r_c = quat_conj_f32(p_r);
            let v_off = h * hd + blk * 4;

            let qv = [
                q_slice[v_off],
                q_slice[v_off + 1],
                q_slice[v_off + 2],
                q_slice[v_off + 3],
            ];
            let q_rot = quat_mul_f32(quat_mul_f32(q_l, qv), q_r_c);
            q_slice[v_off..v_off + 4].copy_from_slice(&q_rot);

            let kv = [
                k_slice[v_off],
                k_slice[v_off + 1],
                k_slice[v_off + 2],
                k_slice[v_off + 3],
            ];
            let k_rot = quat_mul_f32(quat_mul_f32(q_l, kv), q_r_c);
            k_slice[v_off..v_off + 4].copy_from_slice(&k_rot);

            let vv = [
                v_slice[v_off],
                v_slice[v_off + 1],
                v_slice[v_off + 2],
                v_slice[v_off + 3],
            ];
            let v_rot = quat_mul_f32(quat_mul_f32(p_l, vv), p_r_c);
            v_slice[v_off..v_off + 4].copy_from_slice(&v_rot);
        }
    }

    cache.push(k_slice, v_slice, pos);

    let mut o_sdpa = vec![0.0; dim];
    ring_swa_attend(
        q_slice,
        &cache.k,
        &cache.v,
        cache.len,
        dim,
        num_heads,
        &mut o_sdpa,
    );

    for h in 0..num_heads {
        for blk in 0..b4 {
            let chain_idx = h * b4 + blk;
            let p_l_c = quat_conj_f32(rotors.p_l[chain_idx]);
            let p_r = rotors.p_r[chain_idx];
            let v_off = h * hd + blk * 4;
            let ov = [
                o_sdpa[v_off],
                o_sdpa[v_off + 1],
                o_sdpa[v_off + 2],
                o_sdpa[v_off + 3],
            ];
            let pulled = quat_mul_f32(quat_mul_f32(p_l_c, ov), p_r);
            out_pull[v_off..v_off + 4].copy_from_slice(&pulled);
        }
    }
}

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
        rotors: &mut SpinRotorChain,
        pos: usize,
    ) {
        let d = x.len();
        let mut h1 = vec![0.0; d];
        rmsnorm(x, &self.norm1, RMS_EPS, &mut h1);

        let mut qkv = vec![0.0; 3 * d];
        self.w_qkv.gemv(&h1, &mut qkv);
        let mut omega = vec![0.0; 2 * d];
        self.w_omega.gemv(&h1, &mut omega);

        let (q_slice, kv_slice) = qkv.split_at_mut(d);
        let (k_slice, v_slice) = kv_slice.split_at_mut(d);

        let mut o_pull = vec![0.0; d];
        spin_vo_rope_step_and_attend(
            q_slice,
            k_slice,
            v_slice,
            &omega,
            rotors,
            cache,
            pos,
            &mut o_pull,
        );

        let mut attn_o = vec![0.0; d];
        self.w_o.gemv(&o_pull, &mut attn_o);
        axpy_inplace(x, &attn_o, 1.0);

        let mut h2 = vec![0.0; d];
        rmsnorm(x, &self.norm2, RMS_EPS, &mut h2);
        let f = self.w_up.rows();
        let mut up = vec![0.0; f];
        self.w_up.gemv(&h2, &mut up);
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
        push_mat(
            tensors,
            format!("{prefix}.w_write_gate"),
            &self.w_write_gate,
        );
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

    /// Exact 2D causal lattice step (`core_block_fwd_compacted` + `k_g02_looped_moe4_rw_fwd_impl`).
    #[allow(clippy::too_many_arguments)]
    fn forward_lattice_step(
        &self,
        z_cur: &mut [f32],
        step_state: &mut CoreLatticeStepState,
        prev_depth_bank: Option<&[f32]>,
        next_depth_bank: &mut [f32],
        loop_emb_slice: &[f32],
        router_bal_bias: &[f32],
        beta_write_slice: &[f32],
        lambda_raw: f32,
        pos: usize,
    ) {
        const A0: f32 = 0.860;
        const A1: f32 = 0.985;
        const A2: f32 = 0.880;
        const A3: f32 = 0.990;

        let d = z_cur.len();
        let hm = self.theta_qaks.len();
        let d_mem = hm * MEM_HEAD_DIM;

        let mut h1 = vec![0.0; d];
        rmsnorm(z_cur, &self.norm1, RMS_EPS, &mut h1);

        let mut h_routed = h1.clone();
        axpy_inplace(&mut h_routed, loop_emb_slice, 1.0);

        let mut qkv = vec![0.0; 3 * d];
        self.w_qkv.gemv(&h1, &mut qkv);
        let mut omega = vec![0.0; 2 * d];
        self.w_omega.gemv(&h1, &mut omega);
        let mut k_mem = vec![0.0; d_mem];
        self.w_k_mem.gemv(&h1, &mut k_mem);
        let mut v_mem = vec![0.0; d_mem];
        self.w_v_mem.gemv(&h1, &mut v_mem);

        let mut q_mem = vec![0.0; d_mem];
        self.w_q_mem.gemv(&h_routed, &mut q_mem);
        let mut router_raw = [0.0f32; NUM_MEM_EXPERTS];
        self.w_router.gemv(&h_routed, &mut router_raw);
        let mut write_raw = vec![0.0f32; hm];
        self.w_write_gate.gemv(&h_routed, &mut write_raw);

        let (q_s, kv_s) = qkv.split_at_mut(d);
        let (k_s, v_s) = kv_s.split_at_mut(d);
        let mut o_pull = vec![0.0; d];
        spin_vo_rope_step_and_attend(
            q_s,
            k_s,
            v_s,
            &omega,
            &mut step_state.rotors,
            &mut step_state.cache,
            pos,
            &mut o_pull,
        );
        let mut swa_proj = vec![0.0; d];
        self.w_o_swa.gemv(&o_pull, &mut swa_proj);

        let mut probs = [0.0f32; NUM_MEM_EXPERTS];
        for e in 0..NUM_MEM_EXPERTS {
            let capped = 2.5 * (router_raw[e] / 2.5).tanh();
            probs[e] = capped + router_bal_bias.get(e).copied().unwrap_or(0.0);
        }
        softmax_inplace(&mut probs);

        let lam = if prev_depth_bank.is_some() {
            sigmoid(lambda_raw)
        } else {
            0.0
        };
        let one_m_lam = 1.0 - lam;

        let bw0 = beta_write_slice.first().copied().unwrap_or(0.0);
        let bw1 = beta_write_slice.get(1).copied().unwrap_or(0.0);
        let bw2 = beta_write_slice.get(2).copied().unwrap_or(0.0);
        let bw3 = beta_write_slice.get(3).copied().unwrap_or(0.0);

        let mut y_mem = vec![0.0f32; d_mem];

        for (h, &wraw) in write_raw.iter().enumerate().take(hm) {
            let v_off = h * MEM_HEAD_DIM;
            let q_h = &q_mem[v_off..v_off + MEM_HEAD_DIM];
            let k_h_raw = &k_mem[v_off..v_off + MEM_HEAD_DIM];
            let v_h = &v_mem[v_off..v_off + MEM_HEAD_DIM];

            let c_qaks = self.theta_qaks[h].tanh();
            let mut u = [0.0f32; MEM_HEAD_DIM];
            let mut u_sq = 0.0f32;
            for j in 0..MEM_HEAD_DIM {
                let uj = k_h_raw[j] + c_qaks * q_h[j];
                u[j] = uj;
                u_sq += uj * uj;
            }
            let inv_u = 1.0 / (u_sq + 1e-6).sqrt();
            let mut k_hat = [0.0f32; MEM_HEAD_DIM];
            for j in 0..MEM_HEAD_DIM {
                k_hat[j] = u[j] * inv_u;
            }

            let eta0 = sigmoid(wraw + bw0) * (0.25 + 0.75 * probs[0]);
            let eta1 = sigmoid(wraw + bw1) * (0.25 + 0.75 * probs[1]);
            let eta2 = sigmoid(wraw + bw2) * (0.25 + 0.75 * probs[2]);
            let eta3 = sigmoid(wraw + bw3) * (0.25 + 0.75 * probs[3]);

            let head_bank_off = h * NUM_MEM_EXPERTS * MEM_MAT_ELEMS;

            for i in 0..MEM_HEAD_DIM {
                let row_off = i * MEM_HEAD_DIM;
                let mut y0_i = 0.0f32;
                let mut y1_i = 0.0f32;
                let mut y2_i = 0.0f32;
                let mut y3_i = 0.0f32;
                let mut vhat2_i = 0.0f32;
                let mut vhat3_i = 0.0f32;

                let mut tb0_row = [0.0f32; MEM_HEAD_DIM];
                let mut tb1_row = [0.0f32; MEM_HEAD_DIM];
                let mut tb2_row = [0.0f32; MEM_HEAD_DIM];
                let mut tb3_row = [0.0f32; MEM_HEAD_DIM];

                for j in 0..MEM_HEAD_DIM {
                    let idx0 = head_bank_off + row_off + j;
                    let idx1 = idx0 + MEM_MAT_ELEMS;
                    let idx2 = idx0 + 2 * MEM_MAT_ELEMS;
                    let idx3 = idx0 + 3 * MEM_MAT_ELEMS;

                    let (tb0, tb1, tb2, tb3) = if let Some(pb) = prev_depth_bank {
                        (
                            one_m_lam * step_state.bank[idx0] + lam * pb[idx0],
                            one_m_lam * step_state.bank[idx1] + lam * pb[idx1],
                            one_m_lam * step_state.bank[idx2] + lam * pb[idx2],
                            one_m_lam * step_state.bank[idx3] + lam * pb[idx3],
                        )
                    } else {
                        (
                            step_state.bank[idx0],
                            step_state.bank[idx1],
                            step_state.bank[idx2],
                            step_state.bank[idx3],
                        )
                    };

                    tb0_row[j] = tb0;
                    tb1_row[j] = tb1;
                    tb2_row[j] = tb2;
                    tb3_row[j] = tb3;

                    let qj = q_h[j];
                    let kj = k_hat[j];
                    y0_i += tb0 * qj;
                    y1_i += tb1 * qj;
                    y2_i += tb2 * qj;
                    y3_i += tb3 * qj;
                    vhat2_i += tb2 * kj;
                    vhat3_i += tb3 * kj;
                }

                y_mem[v_off + i] =
                    probs[0] * y0_i + probs[1] * y1_i + probs[2] * y2_i + probs[3] * y3_i;

                let vi = v_h[i];
                let err2_i = vi - vhat2_i;
                let err3_i = vi - vhat3_i;

                for j in 0..MEM_HEAD_DIM {
                    let kj = k_hat[j];
                    let nb0 = A0 * tb0_row[j] + eta0 * vi * kj;
                    let nb1 = A1 * tb1_row[j] + eta1 * vi * kj;
                    let nb2 = A2 * tb2_row[j] + eta2 * err2_i * kj;
                    let nb3 = A3 * tb3_row[j] + eta3 * err3_i * kj;

                    let idx0 = head_bank_off + row_off + j;
                    let idx1 = idx0 + MEM_MAT_ELEMS;
                    let idx2 = idx0 + 2 * MEM_MAT_ELEMS;
                    let idx3 = idx0 + 3 * MEM_MAT_ELEMS;

                    step_state.bank[idx0] = nb0;
                    step_state.bank[idx1] = nb1;
                    step_state.bank[idx2] = nb2;
                    step_state.bank[idx3] = nb3;

                    next_depth_bank[idx0] = nb0;
                    next_depth_bank[idx1] = nb1;
                    next_depth_bank[idx2] = nb2;
                    next_depth_bank[idx3] = nb3;
                }
            }
        }

        let mut mem_proj = vec![0.0; d];
        self.w_o_mem.gemv(&y_mem, &mut mem_proj);

        axpy_inplace(z_cur, &swa_proj, 1.0);
        axpy_inplace(z_cur, &mem_proj, 1.0);

        let mut h2 = vec![0.0; d];
        rmsnorm(z_cur, &self.norm2, RMS_EPS, &mut h2);
        let f = self.w_up.rows();
        let mut up = vec![0.0; f];
        self.w_up.gemv(&h2, &mut up);
        relu2_inplace(&mut up);
        let mut down = vec![0.0; d];
        self.w_down.gemv(&up, &mut down);
        axpy_inplace(z_cur, &down, 1.0);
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

    /// Exact `forward_operators(z_prev, h_norm)` + Straight-Through Hard 1-Hot `k_star` + `gated_lerp_fwd`.
    pub fn compute_modes_from_zprev_and_hnorm(
        &self,
        z_prev: &[f32],
        h_norm: &[f32],
    ) -> (Vec<Vec<f32>>, Vec<f32>, usize, Vec<f32>) {
        let d = h_norm.len();
        let mut op_raw = vec![0.0; self.k_hyp * 10 * self.n_blocks];
        self.w_op.gemv(h_norm, &mut op_raw);

        let mut mode_logits = vec![0.0; self.k_hyp];
        self.w_pi.gemv(h_norm, &mut mode_logits);

        let mut k_star = 0usize;
        let mut best_logit = f32::NEG_INFINITY;
        for (k, &lg) in mode_logits.iter().enumerate() {
            if lg > best_logit {
                best_logit = lg;
                k_star = k;
            }
        }

        let mut mode_probs = mode_logits.clone();
        softmax_inplace(&mut mode_probs);

        let mut modes = Vec::with_capacity(self.k_hyp);
        for k in 0..self.k_hyp {
            let mut e_hat_k = vec![0.0; d];
            let k_off = k * 10 * self.n_blocks;
            for b in 0..self.n_blocks {
                let d_off = b * 4;
                if d_off + 4 <= d {
                    let p_off = k_off + b * 10;
                    let z_blk = [
                        z_prev[d_off],
                        z_prev[d_off + 1],
                        z_prev[d_off + 2],
                        z_prev[d_off + 3],
                    ];
                    let omega_l = [op_raw[p_off], op_raw[p_off + 1], op_raw[p_off + 2]];
                    let omega_r = [op_raw[p_off + 3], op_raw[p_off + 4], op_raw[p_off + 5]];
                    let dv = [
                        op_raw[p_off + 6],
                        op_raw[p_off + 7],
                        op_raw[p_off + 8],
                        op_raw[p_off + 9],
                    ];
                    let gam = self.gamma[k * self.n_blocks + b];
                    let blk_out = gopa_spin4_op_block(&z_blk, &omega_l, &omega_r, &dv, gam);
                    e_hat_k[d_off..d_off + 4].copy_from_slice(&blk_out);
                }
            }
            modes.push(e_hat_k);
        }

        let h_plan = self.mix_h_plan(h_norm, &modes[k_star]);
        (modes, mode_probs, k_star, h_plan)
    }

    pub fn mix_h_plan(&self, h_norm: &[f32], z_pred: &[f32]) -> Vec<f32> {
        let g = gated_lerp_weight(self.g_op_mix[0]);
        let mut h_plan = Vec::with_capacity(h_norm.len());
        for (&hn, &zp) in h_norm.iter().zip(z_pred.iter()) {
            h_plan.push(hn + g * (zp - hn));
        }
        h_plan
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

    /// Exact `bridge_fwd` (`p = dz_step + w_bridge_up * silu(w_bridge_down * z_new)`).
    fn bridge_fwd(&self, dz_step: &[f32], z_new: &[f32], p_out: &mut [f32]) {
        let rb = self.w_bridge_down.rows();
        let mut h_pre = vec![0.0; rb];
        self.w_bridge_down.gemv(z_new, &mut h_pre);
        for v in &mut h_pre {
            *v = silu(*v);
        }
        p_out.copy_from_slice(dz_step);
        self.w_bridge_up.gemv_add(&h_pre, p_out);
    }

    /// Exact `k_arl_commit_fwd_f32` (`y_new = y_prev + sigmoid((wp.p + wd.(z_new - y_prev)) / sqrt(d3) + b_commit[r]) * p`).
    fn commit_fwd(
        &self,
        y_prev: &[f32],
        z_new: &[f32],
        p_buf: &[f32],
        r_idx: usize,
        y_out: &mut [f32],
    ) {
        let d3 = y_prev.len();
        let r = r_idx.min(MAX_LOOP_EMBS - 1);
        let mut wp = vec![0.0; d3];
        let mut wd = vec![0.0; d3];
        self.w_commit_p.copy_row_to_f32(r, &mut wp);
        self.w_commit_delta.copy_row_to_f32(r, &mut wd);

        let mut acc = 0.0f32;
        for i in 0..d3 {
            acc += wp[i] * p_buf[i] + wd[i] * (z_new[i] - y_prev[i]);
        }
        let inv_sd = 1.0 / (d3 as f32).sqrt();
        let v = acc * inv_sd + self.b_commit[r];
        let c = sigmoid(v);
        for i in 0..d3 {
            y_out[i] = y_prev[i] + c * p_buf[i];
        }
    }
}

#[derive(Clone, Debug)]
pub struct WordTrunk {
    pub d_trunk: usize,
    pub h_mem: usize,
    pub default_loops: usize,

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
            h_mem: (spec.h_mem as usize).max(1),
            default_loops: (spec.default_loops as usize).clamp(1, MAX_LOOP_EMBS),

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
        let hm = (spec.h_mem as usize).max(1);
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
            h_mem: hm,
            default_loops: (spec.default_loops as usize).clamp(1, MAX_LOOP_EMBS),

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
        push_mat(
            tensors,
            "tr.w_word_to_byte_slots",
            &self.w_word_to_byte_slots,
        );
        push_mat(tensors, "tr.w_to_byte_ctx", &self.w_to_byte_ctx);
        self.arl.save_hcpt(tensors);
    }

    pub fn z_bos_spherical(&self) -> Vec<f32> {
        let mut out = vec![0.0; self.d_trunk];
        sphere2_project(&self.z_bos_raw, &mut out);
        out
    }

    pub fn encode_word_fiber(&self, w_left: &[f32]) -> Vec<f32> {
        let mut u_raw = vec![0.0; self.d_trunk];
        self.w_word_in.gemv(w_left, &mut u_raw);
        let mut e_sph = vec![0.0; self.d_trunk];
        sphere2_project(&u_raw, &mut e_sph);
        e_sph
    }

    /// Steps causal `WordTrunk` at word `state.word_pos` given `z_prev[w]` (`z_bos_sph` at `w = 0`,
    /// `e_true[w - 1]` at `w >= 1`), updating `plan_out`, `out_slots`, and `out_byte_ctx`.
    pub fn step_z_prev(
        &self,
        z_prev: &[f32],
        state: &mut WordTrunkState,
        plan_out: &mut TrunkWordPlan,
        out_slots: &mut [f32],
        out_byte_ctx: &mut [f32],
    ) {
        let d = self.d_trunk;
        let pos = state.word_pos;

        let mut h = z_prev.to_vec();
        for (i, blk) in self.prelude.iter().enumerate() {
            blk.forward_step(
                &mut h,
                &mut state.prelude_caches[i],
                &mut state.prelude_rotors[i],
                pos,
            );
        }

        let r_loops = self.default_loops;
        let n_core = self.core.len();
        let bank_len = self.h_mem * NUM_MEM_EXPERTS * MEM_MAT_ELEMS;
        let mut prev_depth_bank = vec![0.0f32; bank_len];
        let mut next_depth_bank = vec![0.0f32; bank_len];
        let mut has_prev_depth = false;

        let mut z_pad = h.clone();
        let mut y_pad = h;
        let mut dz_step = vec![0.0; d];
        let mut p_buf = vec![0.0; d];
        let mut y_next = vec![0.0; d];

        for r in 0..r_loops {
            let z_prev_loop = z_pad.clone();
            let y_prev_loop = y_pad.clone();
            let mut z_cur = z_pad;

            let le_off = r * d;
            let bw_off = r * NUM_MEM_EXPERTS;
            let lam_raw = self.lambda_loop[r];

            for (ell, blk) in self.core.iter().enumerate() {
                let step_idx = r * n_core + ell;
                let rb_off = ell * NUM_MEM_EXPERTS;
                let prev_opt = if has_prev_depth {
                    Some(prev_depth_bank.as_slice())
                } else {
                    None
                };
                blk.forward_lattice_step(
                    &mut z_cur,
                    &mut state.core_steps[step_idx],
                    prev_opt,
                    &mut next_depth_bank,
                    &self.loop_emb[le_off..le_off + d],
                    &self.router_bal_bias[rb_off..rb_off + NUM_MEM_EXPERTS],
                    &self.beta_write[bw_off..bw_off + NUM_MEM_EXPERTS],
                    lam_raw,
                    pos,
                );
                core::mem::swap(&mut prev_depth_bank, &mut next_depth_bank);
                has_prev_depth = true;
            }

            let gz = gated_lerp_weight(self.alpha_loop[r]);
            z_pad = vec![0.0; d];
            for i in 0..d {
                let dz = gz * (z_cur[i] - z_prev_loop[i]);
                dz_step[i] = dz;
                z_pad[i] = z_prev_loop[i] + dz;
            }
            self.arl.bridge_fwd(&dz_step, &z_pad, &mut p_buf);
            self.arl
                .commit_fwd(&y_prev_loop, &z_pad, &p_buf, r, &mut y_next);
            y_pad.copy_from_slice(&y_next);
        }

        let mut c_cur = y_pad;
        for (i, blk) in self.coda.iter().enumerate() {
            blk.forward_step(
                &mut c_cur,
                &mut state.coda_caches[i],
                &mut state.coda_rotors[i],
                pos,
            );
        }

        let mut h_norm = vec![0.0; d];
        rmsnorm(&c_cur, &self.norm_out, RMS_EPS, &mut h_norm);

        let (modes, mode_probs, k_star, h_plan) = self
            .op_head
            .compute_modes_from_zprev_and_hnorm(z_prev, &h_norm);

        self.w_word_to_byte_slots.gemv(&h_plan, out_slots);
        self.w_to_byte_ctx.gemv(&h_plan, out_byte_ctx);

        plan_out.h_norm = h_norm;
        plan_out.h_plan = h_plan;
        plan_out.modes = modes;
        plan_out.mode_probs = mode_probs;
        plan_out.k_star = k_star;
        plan_out.loops_used = r_loops;

        state.word_pos = state.word_pos.wrapping_add(1);
    }

    /// Projects an alternative GOPA Spin(4) hypothesis `mode_idx` onto `(h_plan_alt, slots, byte_ctx)`.
    pub fn project_plan_mode(
        &self,
        plan: &TrunkWordPlan,
        mode_idx: usize,
        out_slots: &mut [f32],
        out_byte_ctx: &mut [f32],
    ) -> Vec<f32> {
        let idx = mode_idx.min(plan.modes.len().saturating_sub(1));
        let h_plan = self.op_head.mix_h_plan(&plan.h_norm, &plan.modes[idx]);
        self.w_word_to_byte_slots.gemv(&h_plan, out_slots);
        self.w_to_byte_ctx.gemv(&h_plan, out_byte_ctx);
        h_plan
    }
}
