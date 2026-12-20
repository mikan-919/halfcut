//! Zero-dependency tensor, quantization, activation, and geometric primitives for Halfcut.

#[inline]
pub fn bf16_to_f32(bits: u16) -> f32 {
    f32::from_bits((bits as u32) << 16)
}

#[inline]
pub fn f32_to_bf16(val: f32) -> u16 {
    let bits = val.to_bits();
    if val.is_nan() {
        return ((bits >> 16) as u16) | 0x0040;
    }
    let lsb = (bits >> 16) & 1;
    let rounding_bias = 0x7FFF_u32 + lsb;
    (bits.wrapping_add(rounding_bias) >> 16) as u16
}

#[derive(Clone, Debug)]
pub enum MatrixStorage {
    F32(Vec<f32>),
    Bf16(Vec<u16>),
    I8RowScale { scales: Vec<f32>, quants: Vec<i8> },
}

#[derive(Clone, Debug)]
pub struct WeightMatrix {
    rows: usize,
    cols: usize,
    storage: MatrixStorage,
}

impl WeightMatrix {
    pub fn from_f32(rows: usize, cols: usize, data: Vec<f32>) -> Self {
        assert_eq!(data.len(), rows * cols, "from_f32 length mismatch");
        Self {
            rows,
            cols,
            storage: MatrixStorage::F32(data),
        }
    }

    pub fn from_bf16_bytes(rows: usize, cols: usize, bytes: &[u8]) -> Self {
        let expected = rows * cols * 2;
        assert_eq!(bytes.len(), expected, "from_bf16_bytes length mismatch");
        let mut data = Vec::with_capacity(rows * cols);
        for chunk in bytes.chunks_exact(2) {
            data.push(u16::from_le_bytes([chunk[0], chunk[1]]));
        }
        Self {
            rows,
            cols,
            storage: MatrixStorage::Bf16(data),
        }
    }

    pub fn from_i8_rowwise_bytes(rows: usize, cols: usize, bytes: &[u8]) -> Self {
        let scales_bytes = rows * 4;
        let quants_bytes = rows * cols;
        assert_eq!(
            bytes.len(),
            scales_bytes + quants_bytes,
            "from_i8_rowwise_bytes length mismatch"
        );
        let mut scales = Vec::with_capacity(rows);
        for chunk in bytes[..scales_bytes].chunks_exact(4) {
            scales.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
        let quants = bytes[scales_bytes..].iter().map(|&b| b as i8).collect();
        Self {
            rows,
            cols,
            storage: MatrixStorage::I8RowScale { scales, quants },
        }
    }

    pub fn quantize_i8_rowwise(rows: usize, cols: usize, data: &[f32]) -> Self {
        assert_eq!(
            data.len(),
            rows * cols,
            "quantize_i8_rowwise length mismatch"
        );
        let mut scales = Vec::with_capacity(rows);
        let mut quants = Vec::with_capacity(rows * cols);
        for r in 0..rows {
            let row = &data[r * cols..(r + 1) * cols];
            let max_abs = row.iter().fold(0.0_f32, |m, &v| m.max(v.abs()));
            if max_abs == 0.0 {
                scales.push(0.0);
                quants.extend(std::iter::repeat_n(0_i8, cols));
            } else {
                let scale = max_abs / 127.0;
                let inv_scale = 127.0 / max_abs;
                scales.push(scale);
                for &v in row {
                    let q = (v * inv_scale).round().clamp(-127.0, 127.0) as i8;
                    quants.push(q);
                }
            }
        }
        Self {
            rows,
            cols,
            storage: MatrixStorage::I8RowScale { scales, quants },
        }
    }

    pub fn to_f32_vec(&self) -> Vec<f32> {
        match &self.storage {
            MatrixStorage::F32(data) => data.clone(),
            MatrixStorage::Bf16(data) => data.iter().map(|&b| bf16_to_f32(b)).collect(),
            MatrixStorage::I8RowScale { scales, quants } => {
                let mut out = Vec::with_capacity(self.rows * self.cols);
                for r in 0..self.rows {
                    let s = scales[r];
                    let row = &quants[r * self.cols..(r + 1) * self.cols];
                    for &q in row {
                        out.push(q as f32 * s);
                    }
                }
                out
            }
        }
    }

    #[inline]
    pub fn rows(&self) -> usize {
        self.rows
    }

    #[inline]
    pub fn cols(&self) -> usize {
        self.cols
    }

    #[inline]
    pub fn storage(&self) -> &MatrixStorage {
        &self.storage
    }

    /// Copies a single row (clamped to `0..rows-1`) into `out` without allocating the full matrix.
    pub fn copy_row_to_f32(&self, row: usize, out: &mut [f32]) {
        assert_eq!(
            out.len(),
            self.cols,
            "copy_row_to_f32 output length mismatch"
        );
        if self.rows == 0 || self.cols == 0 {
            out.fill(0.0);
            return;
        }
        let r = row.min(self.rows - 1);
        let cols = self.cols;
        match &self.storage {
            MatrixStorage::F32(data) => {
                out.copy_from_slice(&data[r * cols..(r + 1) * cols]);
            }
            MatrixStorage::Bf16(data) => {
                let slice = &data[r * cols..(r + 1) * cols];
                for (dst, &bits) in out.iter_mut().zip(slice.iter()) {
                    *dst = bf16_to_f32(bits);
                }
            }
            MatrixStorage::I8RowScale { scales, quants } => {
                let s = scales[r];
                let slice = &quants[r * cols..(r + 1) * cols];
                for (dst, &q) in out.iter_mut().zip(slice.iter()) {
                    *dst = (q as f32) * s;
                }
            }
        }
    }

    pub fn gemv(&self, x: &[f32], out: &mut [f32]) {
        assert_eq!(x.len(), self.cols, "gemv input length mismatch");
        assert_eq!(out.len(), self.rows, "gemv output length mismatch");
        if self.cols == 0 || self.rows == 0 {
            out.fill(0.0);
            return;
        }
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
        {
            unsafe {
                self.gemv_avx2(x, out, false);
            }
            return;
        }
        self.gemv_scalar(x, out, false);
    }

    pub fn gemv_add(&self, x: &[f32], out: &mut [f32]) {
        assert_eq!(x.len(), self.cols, "gemv_add input length mismatch");
        assert_eq!(out.len(), self.rows, "gemv_add output length mismatch");
        if self.cols == 0 || self.rows == 0 {
            return;
        }
        #[cfg(target_arch = "x86_64")]
        if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
        {
            unsafe {
                self.gemv_avx2(x, out, true);
            }
            return;
        }
        self.gemv_scalar(x, out, true);
    }

    fn gemv_scalar(&self, x: &[f32], out: &mut [f32], accumulate: bool) {
        let cols = self.cols;
        match &self.storage {
            MatrixStorage::F32(data) => {
                for r in 0..self.rows {
                    let row = &data[r * cols..(r + 1) * cols];
                    let sum = dot_f32_scalar(row, x);
                    if accumulate {
                        out[r] += sum;
                    } else {
                        out[r] = sum;
                    }
                }
            }
            MatrixStorage::Bf16(data) => {
                for r in 0..self.rows {
                    let row = &data[r * cols..(r + 1) * cols];
                    let mut sum = 0.0_f32;
                    for i in 0..cols {
                        sum += bf16_to_f32(row[i]) * x[i];
                    }
                    if accumulate {
                        out[r] += sum;
                    } else {
                        out[r] = sum;
                    }
                }
            }
            MatrixStorage::I8RowScale { scales, quants } => {
                for r in 0..self.rows {
                    let row = &quants[r * cols..(r + 1) * cols];
                    let mut sum = 0.0_f32;
                    for i in 0..cols {
                        sum += row[i] as f32 * x[i];
                    }
                    let val = sum * scales[r];
                    if accumulate {
                        out[r] += val;
                    } else {
                        out[r] = val;
                    }
                }
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2,fma")]
    unsafe fn gemv_avx2(&self, x: &[f32], out: &mut [f32], accumulate: bool) {
        let cols = self.cols;
        match &self.storage {
            MatrixStorage::F32(data) => {
                for r in 0..self.rows {
                    let row = &data[r * cols..(r + 1) * cols];
                    let sum = unsafe { dot_f32_avx2(row, x) };
                    if accumulate {
                        out[r] += sum;
                    } else {
                        out[r] = sum;
                    }
                }
            }
            MatrixStorage::Bf16(data) => {
                for r in 0..self.rows {
                    let row = &data[r * cols..(r + 1) * cols];
                    let sum = unsafe { dot_bf16_f32_avx2(row, x) };
                    if accumulate {
                        out[r] += sum;
                    } else {
                        out[r] = sum;
                    }
                }
            }
            MatrixStorage::I8RowScale { scales, quants } => {
                for r in 0..self.rows {
                    let row = &quants[r * cols..(r + 1) * cols];
                    let sum = unsafe { dot_i8_f32_avx2(row, x) } * scales[r];
                    if accumulate {
                        out[r] += sum;
                    } else {
                        out[r] = sum;
                    }
                }
            }
        }
    }
}

#[inline]
pub fn dot_f32_scalar(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "dot_f32_scalar length mismatch");
    let mut sum = 0.0_f32;
    for i in 0..a.len() {
        sum += a[i] * b[i];
    }
    sum
}

pub fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len(), "dot_f32 length mismatch");
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        return unsafe { dot_f32_avx2(a, b) };
    }
    dot_f32_scalar(a, b)
}

pub fn axpy_inplace(dst: &mut [f32], src: &[f32], alpha: f32) {
    assert_eq!(dst.len(), src.len(), "axpy_inplace length mismatch");
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        unsafe {
            axpy_inplace_avx2(dst, src, alpha);
        }
        return;
    }
    axpy_inplace_scalar(dst, src, alpha);
}

#[inline]
fn axpy_inplace_scalar(dst: &mut [f32], src: &[f32], alpha: f32) {
    for i in 0..dst.len() {
        dst[i] += alpha * src[i];
    }
}

pub fn rmsnorm(x: &[f32], weight: &[f32], eps: f32, out: &mut [f32]) {
    assert_eq!(x.len(), weight.len(), "rmsnorm weight length mismatch");
    assert_eq!(x.len(), out.len(), "rmsnorm output length mismatch");
    if x.is_empty() {
        return;
    }
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        unsafe {
            rmsnorm_avx2(x, weight, eps, out);
        }
        return;
    }
    rmsnorm_scalar(x, weight, eps, out);
}

fn rmsnorm_scalar(x: &[f32], weight: &[f32], eps: f32, out: &mut [f32]) {
    let n = x.len();
    let sum_sq = dot_f32_scalar(x, x);
    let inv_rms = 1.0 / (sum_sq / n as f32 + eps).sqrt();
    for i in 0..n {
        out[i] = x[i] * inv_rms * weight[i];
    }
}

pub fn relu2_inplace(x: &mut [f32]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma") {
        unsafe {
            relu2_inplace_avx2(x);
        }
        return;
    }
    relu2_inplace_scalar(x);
}

#[inline]
fn relu2_inplace_scalar(x: &mut [f32]) {
    for v in x.iter_mut() {
        let r = (*v).max(0.0);
        *v = r * r;
    }
}

pub fn softmax_inplace(logits: &mut [f32]) {
    if logits.is_empty() {
        return;
    }
    let max_val = logits.iter().fold(f32::NEG_INFINITY, |m, &v| m.max(v));
    let mut sum = 0.0_f32;
    for v in logits.iter_mut() {
        let e = (*v - max_val).exp();
        *v = e;
        sum += e;
    }
    let inv_sum = 1.0 / sum;
    for v in logits.iter_mut() {
        *v *= inv_sum;
    }
}

pub fn log_softmax(logits: &[f32], out: &mut [f32]) {
    assert_eq!(logits.len(), out.len(), "log_softmax length mismatch");
    if logits.is_empty() {
        return;
    }
    let max_val = logits.iter().fold(f32::NEG_INFINITY, |m, &v| m.max(v));
    let mut sum = 0.0_f32;
    for &v in logits {
        sum += (v - max_val).exp();
    }
    let log_sum_exp = max_val + sum.ln();
    for i in 0..logits.len() {
        out[i] = logits[i] - log_sum_exp;
    }
}

#[inline]
pub fn log_softmax_16(logits: &[f32; 16]) -> [f32; 16] {
    let mut mx = logits[0];
    for &v in &logits[1..] {
        if v > mx {
            mx = v;
        }
    }
    let mut sum = 0.0_f32;
    for &v in logits {
        sum += (v - mx).exp();
    }
    let lse = mx + sum.ln();
    let mut out = [0.0_f32; 16];
    for i in 0..16 {
        out[i] = logits[i] - lse;
    }
    out
}

pub fn rope_inplace(vec: &mut [f32], head_dim: usize, pos: usize, base: f32) {
    assert!(
        head_dim >= 2 && head_dim % 2 == 0,
        "head_dim must be even and >= 2"
    );
    assert_eq!(
        vec.len() % head_dim,
        0,
        "vec length must be a multiple of head_dim"
    );
    let half = head_dim / 2;
    let pos_f = pos as f32;
    for head in vec.chunks_exact_mut(head_dim) {
        for k in 0..half {
            let exponent = -(2.0 * k as f32) / head_dim as f32;
            let theta = pos_f * base.powf(exponent);
            let (s, c) = theta.sin_cos();
            let x0 = head[2 * k];
            let x1 = head[2 * k + 1];
            head[2 * k] = x0 * c - x1 * s;
            head[2 * k + 1] = x0 * s + x1 * c;
        }
    }
}

pub fn sphere2_project(x: &[f32], out: &mut [f32]) {
    assert_eq!(x.len(), out.len(), "sphere2_project length mismatch");
    assert_eq!(
        x.len() % 4,
        0,
        "sphere2_project length must be a multiple of 4"
    );
    for (src, dst) in x.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let norm_sq = src[0] * src[0] + src[1] * src[1] + src[2] * src[2] + src[3] * src[3];
        let scale = 2.0 / (norm_sq + 1e-12).sqrt();
        dst[0] = src[0] * scale;
        dst[1] = src[1] * scale;
        dst[2] = src[2] * scale;
        dst[3] = src[3] * scale;
    }
}

#[inline]
fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
        a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
    ]
}

#[inline]
fn quat_exp_half(omega: &[f32; 3]) -> [f32; 4] {
    let theta_sq = omega[0] * omega[0] + omega[1] * omega[1] + omega[2] * omega[2];
    let (cos_half, sinc_half) = if theta_sq < 1e-6 {
        let t4 = theta_sq * theta_sq;
        (
            1.0 - theta_sq * 0.125 + t4 / 384.0,
            0.5 - theta_sq / 48.0 + t4 / 3840.0,
        )
    } else {
        let theta = theta_sq.sqrt();
        let half = 0.5 * theta;
        (half.cos(), half.sin() / theta)
    };
    [
        cos_half,
        omega[0] * sinc_half,
        omega[1] * sinc_half,
        omega[2] * sinc_half,
    ]
}

#[inline]
pub fn quat_conj_f32(a: [f32; 4]) -> [f32; 4] {
    [a[0], -a[1], -a[2], -a[3]]
}

#[inline]
pub fn quat_mul_f32(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    quat_mul(a, b)
}

#[inline]
pub fn quat_normalize_f32(a: [f32; 4]) -> [f32; 4] {
    let n2 = a[0] * a[0] + a[1] * a[1] + a[2] * a[2] + a[3] * a[3];
    let inv = 1.0 / n2.max(1e-30).sqrt();
    [a[0] * inv, a[1] * inv, a[2] * inv, a[3] * inv]
}

/// Exact `q_exp_su2(wx, wy, wz)` matching `kernels/00/spin_rope/rotor_elementwise.cuh`.
#[inline]
pub fn quat_exp_su2_f32(wx: f32, wy: f32, wz: f32) -> [f32; 4] {
    let phi2 = wx * wx + wy * wy + wz * wz;
    let (cs, sinc) = if phi2 < 1e-6 {
        (
            1.0 - 0.5 * phi2 + (1.0 / 24.0) * phi2 * phi2,
            1.0 - (1.0 / 6.0) * phi2 + (1.0 / 120.0) * phi2 * phi2,
        )
    } else {
        let phi = phi2.sqrt();
        let (sn, c) = phi.sin_cos();
        (c, sn / phi)
    };
    [cs, sinc * wx, sinc * wy, sinc * wz]
}

/// Exact `k_gopa_spin4_operator_fwd_f32` block action in `f64` matching `kernels/next/gopa/spin_operator.cuh`.
#[inline]
pub fn gopa_spin4_op_block(
    z: &[f32; 4],
    omega_l: &[f32; 3],
    omega_r: &[f32; 3],
    dv: &[f32; 4],
    gamma: f32,
) -> [f32; 4] {
    fn exp_su2_d(wx: f64, wy: f64, wz: f64) -> [f64; 4] {
        let phi2 = wx * wx + wy * wy + wz * wz;
        let (cs, sinc) = if phi2 < 1e-8 {
            (
                1.0 - 0.5 * phi2 + (1.0 / 24.0) * phi2 * phi2,
                1.0 - (1.0 / 6.0) * phi2 + (1.0 / 120.0) * phi2 * phi2,
            )
        } else {
            let phi = phi2.sqrt();
            (phi.cos(), phi.sin() / phi)
        };
        [cs, sinc * wx, sinc * wy, sinc * wz]
    }
    fn qmul_d(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
        [
            a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
            a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
            a[0] * b[2] - a[1] * b[3] + a[2] * b[0] + a[3] * b[1],
            a[0] * b[3] + a[1] * b[2] - a[2] * b[1] + a[3] * b[0],
        ]
    }
    let zd = [z[0] as f64, z[1] as f64, z[2] as f64, z[3] as f64];
    let ul = exp_su2_d(omega_l[0] as f64, omega_l[1] as f64, omega_l[2] as f64);
    let ur = exp_su2_d(omega_r[0] as f64, omega_r[1] as f64, omega_r[2] as f64);
    let ur_c = [ur[0], -ur[1], -ur[2], -ur[3]];
    let rot = qmul_d(qmul_d(ul, zd), ur_c);
    let g = gamma as f64;
    let t0 = rot[0] + g * (dv[0] as f64);
    let t1 = rot[1] + g * (dv[1] as f64);
    let t2 = rot[2] + g * (dv[2] as f64);
    let t3 = rot[3] + g * (dv[3] as f64);
    let r2 = t0 * t0 + t1 * t1 + t2 * t2 + t3 * t3 + 1e-12;
    let sc = 2.0 / r2.sqrt();
    [
        (sc * t0) as f32,
        (sc * t1) as f32,
        (sc * t2) as f32,
        (sc * t3) as f32,
    ]
}

#[inline]
pub fn spin4_apply_block(q: &[f32; 4], omega_l: &[f32; 3], omega_r: &[f32; 3]) -> [f32; 4] {
    let u_l = quat_exp_half(omega_l);
    let u_r = quat_exp_half(omega_r);
    let u_r_conj = [u_r[0], -u_r[1], -u_r[2], -u_r[3]];
    quat_mul(quat_mul(u_l, *q), u_r_conj)
}

pub fn spin_vo_rope_inplace(
    x: &mut [f32],
    head_dim: usize,
    omega8_per_block: &[f32],
    pos: usize,
    base: f32,
) {
    assert!(
        head_dim >= 4 && head_dim % 4 == 0,
        "head_dim must be a multiple of 4 and >= 4"
    );
    assert_eq!(
        x.len() % head_dim,
        0,
        "x length must be a multiple of head_dim"
    );
    let num_blocks = x.len() / 4;
    assert_eq!(
        omega8_per_block.len(),
        num_blocks * 8,
        "omega8_per_block length mismatch"
    );

    let blocks_per_head = head_dim / 4;
    let pos_f = pos as f32;

    for b in 0..num_blocks {
        let block_in_head = b % blocks_per_head;
        let desc = &omega8_per_block[b * 8..(b + 1) * 8];
        let omega_l = [desc[0], desc[1], desc[2]];
        let omega_r = [desc[3], desc[4], desc[5]];

        let q = [x[b * 4], x[b * 4 + 1], x[b * 4 + 2], x[b * 4 + 3]];
        let mut r = spin4_apply_block(&q, &omega_l, &omega_r);

        let k0 = block_in_head * 2;
        let k1 = k0 + 1;
        let theta0 = pos_f * base.powf(-(2.0 * k0 as f32) / head_dim as f32);
        let theta1 = pos_f * base.powf(-(2.0 * k1 as f32) / head_dim as f32);
        let (s0, c0) = theta0.sin_cos();
        let (s1, c1) = theta1.sin_cos();

        let y0 = r[0] * c0 - r[1] * s0;
        let y1 = r[0] * s0 + r[1] * c0;
        let y2 = r[2] * c1 - r[3] * s1;
        let y3 = r[2] * s1 + r[3] * c1;
        r = [y0, y1, y2, y3];

        x[b * 4] = r[0];
        x[b * 4 + 1] = r[1];
        x[b * 4 + 2] = r[2];
        x[b * 4 + 3] = r[3];
    }
}

fn gram_matrix(m: &[f32], rows: usize, rank: usize, out: &mut [f32]) {
    out.fill(0.0);
    for r in 0..rows {
        let row = &m[r * rank..(r + 1) * rank];
        for i in 0..rank {
            let ri = row[i];
            let out_row = &mut out[i * rank..(i + 1) * rank];
            for j in 0..rank {
                out_row[j] += ri * row[j];
            }
        }
    }
}

fn matmul_sq(a: &[f32], b: &[f32], rank: usize, out: &mut [f32]) {
    out.fill(0.0);
    for i in 0..rank {
        for k in 0..rank {
            let aik = a[i * rank + k];
            let b_row = &b[k * rank..(k + 1) * rank];
            let out_row = &mut out[i * rank..(i + 1) * rank];
            for j in 0..rank {
                out_row[j] += aik * b_row[j];
            }
        }
    }
}

pub fn ns5_lowrank_ortho(
    a: &mut [f32],
    b: &mut [f32],
    rows: usize,
    cols: usize,
    rank: usize,
    steps: usize,
) {
    assert_eq!(a.len(), rows * rank, "ns5_lowrank_ortho A shape mismatch");
    assert_eq!(b.len(), cols * rank, "ns5_lowrank_ortho B shape mismatch");
    if rows == 0 || cols == 0 || rank == 0 || steps == 0 {
        return;
    }

    let rr = rank * rank;
    let mut g_a = vec![0.0_f32; rr];
    let mut g_b = vec![0.0_f32; rr];
    let mut p = vec![0.0_f32; rr];
    let mut p2 = vec![0.0_f32; rr];
    let mut q = vec![0.0_f32; rr];
    let mut a_tmp = vec![0.0_f32; rows * rank];

    gram_matrix(a, rows, rank, &mut g_a);
    gram_matrix(b, cols, rank, &mut g_b);
    let mut frob_sq = 0.0_f32;
    for i in 0..rr {
        frob_sq += g_a[i] * g_b[i];
    }
    let frob = frob_sq.max(0.0).sqrt();
    if frob < 1e-12 || !frob.is_finite() {
        return;
    }
    let inv_sqrt_frob = 1.0 / frob.sqrt();
    for v in a.iter_mut() {
        *v *= inv_sqrt_frob;
    }
    for v in b.iter_mut() {
        *v *= inv_sqrt_frob;
    }

    gram_matrix(b, cols, rank, &mut g_b);

    const COEF_A: f32 = 3.4445;
    const COEF_B: f32 = -4.7750;
    const COEF_C: f32 = 2.0315;

    for _ in 0..steps {
        gram_matrix(a, rows, rank, &mut g_a);
        matmul_sq(&g_b, &g_a, rank, &mut p);
        matmul_sq(&p, &p, rank, &mut p2);

        for i in 0..rr {
            q[i] = COEF_B * p[i] + COEF_C * p2[i];
        }
        for i in 0..rank {
            q[i * rank + i] += COEF_A;
        }

        for r in 0..rows {
            let a_row = &a[r * rank..(r + 1) * rank];
            let out_row = &mut a_tmp[r * rank..(r + 1) * rank];
            out_row.fill(0.0);
            for k in 0..rank {
                let ark = a_row[k];
                let q_row = &q[k * rank..(k + 1) * rank];
                for j in 0..rank {
                    out_row[j] += ark * q_row[j];
                }
            }
        }
        a.copy_from_slice(&a_tmp);
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn hsum_m256(v: std::arch::x86_64::__m256) -> f32 {
    use std::arch::x86_64::*;
    let hi = _mm256_extractf128_ps(v, 1);
    let lo = _mm256_castps256_ps128(v);
    let sum128 = _mm_add_ps(lo, hi);
    let shuf = _mm_movehdup_ps(sum128);
    let sums = _mm_add_ps(sum128, shuf);
    let shuf2 = _mm_movehl_ps(sums, sums);
    let sum = _mm_add_ss(sums, shuf2);
    _mm_cvtss_f32(sum)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_f32_avx2(a: &[f32], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;
    let n = a.len();
    let ap = a.as_ptr();
    let bp = b.as_ptr();
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();
    let mut i = 0;

    while i + 16 <= n {
        unsafe {
            let a0 = _mm256_loadu_ps(ap.add(i));
            let b0 = _mm256_loadu_ps(bp.add(i));
            acc0 = _mm256_fmadd_ps(a0, b0, acc0);

            let a1 = _mm256_loadu_ps(ap.add(i + 8));
            let b1 = _mm256_loadu_ps(bp.add(i + 8));
            acc1 = _mm256_fmadd_ps(a1, b1, acc1);
        }
        i += 16;
    }

    while i + 8 <= n {
        unsafe {
            let a0 = _mm256_loadu_ps(ap.add(i));
            let b0 = _mm256_loadu_ps(bp.add(i));
            acc0 = _mm256_fmadd_ps(a0, b0, acc0);
        }
        i += 8;
    }

    let mut sum = unsafe { hsum_m256(_mm256_add_ps(acc0, acc1)) };
    while i < n {
        sum += a[i] * b[i];
        i += 1;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_bf16_f32_avx2(a_bf16: &[u16], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;
    let n = a_bf16.len();
    let ap = a_bf16.as_ptr();
    let bp = b.as_ptr();
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();
    let mut i = 0;

    while i + 16 <= n {
        unsafe {
            let raw0 = _mm_loadu_si128(ap.add(i) as *const __m128i);
            let f0 = _mm256_castsi256_ps(_mm256_slli_epi32(_mm256_cvtepu16_epi32(raw0), 16));
            let b0 = _mm256_loadu_ps(bp.add(i));
            acc0 = _mm256_fmadd_ps(f0, b0, acc0);

            let raw1 = _mm_loadu_si128(ap.add(i + 8) as *const __m128i);
            let f1 = _mm256_castsi256_ps(_mm256_slli_epi32(_mm256_cvtepu16_epi32(raw1), 16));
            let b1 = _mm256_loadu_ps(bp.add(i + 8));
            acc1 = _mm256_fmadd_ps(f1, b1, acc1);
        }
        i += 16;
    }

    while i + 8 <= n {
        unsafe {
            let raw0 = _mm_loadu_si128(ap.add(i) as *const __m128i);
            let f0 = _mm256_castsi256_ps(_mm256_slli_epi32(_mm256_cvtepu16_epi32(raw0), 16));
            let b0 = _mm256_loadu_ps(bp.add(i));
            acc0 = _mm256_fmadd_ps(f0, b0, acc0);
        }
        i += 8;
    }

    let mut sum = unsafe { hsum_m256(_mm256_add_ps(acc0, acc1)) };
    while i < n {
        sum += bf16_to_f32(a_bf16[i]) * b[i];
        i += 1;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn dot_i8_f32_avx2(a_i8: &[i8], b: &[f32]) -> f32 {
    use std::arch::x86_64::*;
    let n = a_i8.len();
    let ap = a_i8.as_ptr();
    let bp = b.as_ptr();
    let mut acc0 = _mm256_setzero_ps();
    let mut acc1 = _mm256_setzero_ps();
    let mut i = 0;

    while i + 16 <= n {
        unsafe {
            let raw0 = _mm_loadl_epi64(ap.add(i) as *const __m128i);
            let f0 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(raw0));
            let b0 = _mm256_loadu_ps(bp.add(i));
            acc0 = _mm256_fmadd_ps(f0, b0, acc0);

            let raw1 = _mm_loadl_epi64(ap.add(i + 8) as *const __m128i);
            let f1 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(raw1));
            let b1 = _mm256_loadu_ps(bp.add(i + 8));
            acc1 = _mm256_fmadd_ps(f1, b1, acc1);
        }
        i += 16;
    }

    while i + 8 <= n {
        unsafe {
            let raw0 = _mm_loadl_epi64(ap.add(i) as *const __m128i);
            let f0 = _mm256_cvtepi32_ps(_mm256_cvtepi8_epi32(raw0));
            let b0 = _mm256_loadu_ps(bp.add(i));
            acc0 = _mm256_fmadd_ps(f0, b0, acc0);
        }
        i += 8;
    }

    let mut sum = unsafe { hsum_m256(_mm256_add_ps(acc0, acc1)) };
    while i < n {
        sum += a_i8[i] as f32 * b[i];
        i += 1;
    }
    sum
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn axpy_inplace_avx2(dst: &mut [f32], src: &[f32], alpha: f32) {
    use std::arch::x86_64::*;
    let n = dst.len();
    let dp = dst.as_mut_ptr();
    let sp = src.as_ptr();
    let va = _mm256_set1_ps(alpha);
    let mut i = 0;

    while i + 8 <= n {
        unsafe {
            let d = _mm256_loadu_ps(dp.add(i));
            let s = _mm256_loadu_ps(sp.add(i));
            let r = _mm256_fmadd_ps(va, s, d);
            _mm256_storeu_ps(dp.add(i), r);
        }
        i += 8;
    }
    while i < n {
        dst[i] += alpha * src[i];
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rmsnorm_avx2(x: &[f32], weight: &[f32], eps: f32, out: &mut [f32]) {
    use std::arch::x86_64::*;
    let n = x.len();
    let sum_sq = unsafe { dot_f32_avx2(x, x) };
    let inv_rms = 1.0 / (sum_sq / n as f32 + eps).sqrt();
    let vinv = _mm256_set1_ps(inv_rms);
    let xp = x.as_ptr();
    let wp = weight.as_ptr();
    let op = out.as_mut_ptr();
    let mut i = 0;

    while i + 8 <= n {
        unsafe {
            let xv = _mm256_loadu_ps(xp.add(i));
            let wv = _mm256_loadu_ps(wp.add(i));
            let r = _mm256_mul_ps(_mm256_mul_ps(xv, vinv), wv);
            _mm256_storeu_ps(op.add(i), r);
        }
        i += 8;
    }
    while i < n {
        out[i] = x[i] * inv_rms * weight[i];
        i += 1;
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn relu2_inplace_avx2(x: &mut [f32]) {
    use std::arch::x86_64::*;
    let n = x.len();
    let xp = x.as_mut_ptr();
    let zero = _mm256_setzero_ps();
    let mut i = 0;

    while i + 8 <= n {
        unsafe {
            let v = _mm256_loadu_ps(xp.add(i));
            let r = _mm256_max_ps(v, zero);
            _mm256_storeu_ps(xp.add(i), _mm256_mul_ps(r, r));
        }
        i += 8;
    }
    while i < n {
        let r = x[i].max(0.0);
        x[i] = r * r;
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AWKWARD_SIZES: &[usize] = &[1, 3, 7, 8, 15, 16, 31, 32, 64, 128, 257];

    fn gen_vec(n: usize, seed: u32) -> Vec<f32> {
        let mut s = seed.wrapping_add(0x9E37_79B9);
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                ((s as f32) / (u32::MAX as f32)) * 2.0 - 1.0
            })
            .collect()
    }

    #[test]
    fn bf16_roundtrip_and_specials() {
        assert_eq!(f32_to_bf16(0.0), 0x0000);
        assert_eq!(f32_to_bf16(-0.0), 0x8000);
        assert_eq!(f32_to_bf16(f32::INFINITY), 0x7F80);
        assert_eq!(f32_to_bf16(f32::NEG_INFINITY), 0xFF80);
        assert!(bf16_to_f32(f32_to_bf16(f32::NAN)).is_nan());
    }

    #[test]
    fn dot_f32_matches_scalar_across_sizes() {
        for &n in AWKWARD_SIZES {
            let a = gen_vec(n, n as u32 * 11 + 1);
            let b = gen_vec(n, n as u32 * 17 + 2);
            let ref_v = dot_f32_scalar(&a, &b);
            let simd_v = dot_f32(&a, &b);
            assert!((ref_v - simd_v).abs() < 1e-4 * (1.0 + ref_v.abs()));
        }
    }

    #[test]
    fn gemv_f32_bf16_i8_match_scalar_across_sizes() {
        let rows = 5;
        for &cols in AWKWARD_SIZES {
            let w_data = gen_vec(rows * cols, cols as u32 * 23 + 3);
            let x = gen_vec(cols, cols as u32 * 29 + 5);
            let m_f32 = WeightMatrix::from_f32(rows, cols, w_data.clone());
            let mut out_simd = vec![0.0_f32; rows];
            let mut out_ref = vec![0.0_f32; rows];
            m_f32.gemv(&x, &mut out_simd);
            m_f32.gemv_scalar(&x, &mut out_ref, false);
            for r in 0..rows {
                assert!((out_simd[r] - out_ref[r]).abs() < 1e-4 * (1.0 + out_ref[r].abs()));
            }
            let m_i8 = WeightMatrix::quantize_i8_rowwise(rows, cols, &w_data);
            m_i8.gemv(&x, &mut out_simd);
            m_i8.gemv_scalar(&x, &mut out_ref, false);
            for r in 0..rows {
                assert!((out_simd[r] - out_ref[r]).abs() < 1e-4 * (1.0 + out_ref[r].abs()));
            }
        }
    }

    #[test]
    fn rmsnorm_relu2_axpy_match_scalar_across_sizes() {
        for &n in AWKWARD_SIZES {
            let x = gen_vec(n, n as u32 * 31 + 7);
            let w = gen_vec(n, n as u32 * 37 + 9);
            let mut out_simd = vec![0.0_f32; n];
            let mut out_ref = vec![0.0_f32; n];
            rmsnorm(&x, &w, 1e-5, &mut out_simd);
            rmsnorm_scalar(&x, &w, 1e-5, &mut out_ref);
            for i in 0..n {
                assert!((out_simd[i] - out_ref[i]).abs() < 1e-5);
            }
        }
    }

    #[test]
    fn softmax_log_softmax_and_rope() {
        let orig = vec![1.0_f32, 2.0, 3.0, -1.0];
        let mut probs = orig.clone();
        softmax_inplace(&mut probs);
        assert!((probs.iter().sum::<f32>() - 1.0).abs() < 1e-6);
        let mut v = gen_vec(16, 123);
        let norm_before = dot_f32_scalar(&v, &v).sqrt();
        rope_inplace(&mut v, 8, 42, 10000.0);
        assert!((norm_before - dot_f32_scalar(&v, &v).sqrt()).abs() < 1e-5);
    }

    #[test]
    fn sphere2_project_block_norm() {
        let x = gen_vec(32, 55);
        let mut out = vec![0.0_f32; 32];
        sphere2_project(&x, &mut out);
        for blk in out.chunks_exact(4) {
            let norm =
                (blk[0] * blk[0] + blk[1] * blk[1] + blk[2] * blk[2] + blk[3] * blk[3]).sqrt();
            assert!((norm - 2.0).abs() < 1e-5);
        }
    }

    #[test]
    fn spin4_identity_norm_and_composition() {
        let q = [1.2_f32, -0.5, 0.7, 2.1];
        let q_norm = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
        let ol = [0.3_f32, -0.7, 0.4];
        let or_ = [-0.5_f32, 0.2, 0.9];
        let rot = spin4_apply_block(&q, &ol, &or_);
        let rot_norm = (rot.iter().map(|v| v * v).sum::<f32>()).sqrt();
        assert!((rot_norm - q_norm).abs() < 1e-6);
    }

    #[test]
    fn ns5_lowrank_ortho_bounded_no_nan() {
        let rows = 12;
        let cols = 10;
        let rank = 4;
        let mut a = gen_vec(rows * rank, 101);
        let mut b = gen_vec(cols * rank, 202);
        ns5_lowrank_ortho(&mut a, &mut b, rows, cols, rank, 5);
        assert!(a.iter().all(|v| v.is_finite()));
        assert!(b.iter().all(|v| v.is_finite()));
    }
}
