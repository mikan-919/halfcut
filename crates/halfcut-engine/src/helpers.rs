//! Shared deterministic RNG, tensor loading/saving, and math helpers.

use halfcut_format::{DType, HcptBundle, TensorRecord};
use halfcut_tensor::{MatrixStorage, WeightMatrix, dot_f32, softmax_inplace};

#[derive(Clone, Debug)]
pub(crate) struct Rng64 {
    state: u64,
}

impl Rng64 {
    pub(crate) fn new(seed: u64) -> Self {
        Self {
            state: if seed == 0 {
                0x9E37_79B9_7F4A_7C15
            } else {
                seed
            },
        }
    }

    pub(crate) fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    pub(crate) fn next_f32_symmetric(&mut self, scale: f32) -> f32 {
        let u = ((self.next_u64() >> 40) as f32) / ((1u32 << 24) as f32);
        (u * 2.0 - 1.0) * scale
    }

    pub(crate) fn rand_vec(&mut self, len: usize, scale: f32) -> Vec<f32> {
        (0..len).map(|_| self.next_f32_symmetric(scale)).collect()
    }

    pub(crate) fn rand_matrix(&mut self, rows: usize, cols: usize, scale: f32) -> WeightMatrix {
        WeightMatrix::from_f32(rows, cols, self.rand_vec(rows * cols, scale))
    }
}

pub(crate) fn load_vec(
    bundle: &HcptBundle,
    name: &str,
    expected_len: usize,
) -> Result<Vec<f32>, String> {
    let rec = bundle
        .get(name)
        .ok_or_else(|| format!("missing tensor: {name}"))?;
    let vals = rec.decode_to_f32().map_err(|e| e.to_string())?;
    if vals.len() != expected_len {
        return Err(format!(
            "tensor {name} length mismatch: expected {expected_len}, got {}",
            vals.len()
        ));
    }
    Ok(vals)
}

pub(crate) fn load_vec_opt(bundle: &HcptBundle, name: &str) -> Result<Option<Vec<f32>>, String> {
    match bundle.get(name) {
        Some(rec) => Ok(Some(rec.decode_to_f32().map_err(|e| e.to_string())?)),
        None => Ok(None),
    }
}

pub(crate) fn load_mat(
    bundle: &HcptBundle,
    name: &str,
    rows: usize,
    cols: usize,
) -> Result<WeightMatrix, String> {
    let rec = bundle
        .get(name)
        .ok_or_else(|| format!("missing tensor: {name}"))?;
    if rec.numel() != rows * cols {
        return Err(format!(
            "tensor {name} numel mismatch: expected {}x{}={}, got {:?}",
            rows,
            cols,
            rows * cols,
            rec.shape
        ));
    }
    match rec.dtype {
        DType::F32 => {
            let vals = rec.decode_to_f32().map_err(|e| e.to_string())?;
            Ok(WeightMatrix::from_f32(rows, cols, vals))
        }
        DType::BF16 => {
            if rec.data.len() != rows * cols * 2 {
                return Err(format!("tensor {name} bf16 byte length mismatch"));
            }
            Ok(WeightMatrix::from_bf16_bytes(rows, cols, &rec.data))
        }
        DType::I8RowScale => {
            if rec.data.len() != rows * 4 + rows * cols {
                let vals = rec.decode_to_f32().map_err(|e| e.to_string())?;
                return Ok(WeightMatrix::from_f32(rows, cols, vals));
            }
            Ok(WeightMatrix::from_i8_rowwise_bytes(rows, cols, &rec.data))
        }
    }
}

pub(crate) fn push_vec(
    tensors: &mut Vec<TensorRecord>,
    name: impl Into<String>,
    shape: Vec<usize>,
    vals: &[f32],
) {
    tensors.push(TensorRecord::from_f32(name, shape, vals));
}

pub(crate) fn push_mat(
    tensors: &mut Vec<TensorRecord>,
    name: impl Into<String>,
    mat: &WeightMatrix,
) {
    let rows = mat.rows();
    let cols = mat.cols();
    match mat.storage() {
        MatrixStorage::F32(vals) => {
            tensors.push(TensorRecord::from_f32(name, vec![rows, cols], vals));
        }
        MatrixStorage::Bf16(words) => {
            let mut data = Vec::with_capacity(words.len() * 2);
            for &w in words {
                data.extend_from_slice(&w.to_le_bytes());
            }
            tensors.push(TensorRecord {
                name: name.into(),
                shape: vec![rows, cols],
                dtype: DType::BF16,
                data,
            });
        }
        MatrixStorage::I8RowScale { scales, quants } => {
            let mut data = Vec::with_capacity(scales.len() * 4 + quants.len());
            for &s in scales {
                data.extend_from_slice(&s.to_le_bytes());
            }
            for &q in quants {
                data.push(q as u8);
            }
            tensors.push(TensorRecord {
                name: name.into(),
                shape: vec![rows, cols],
                dtype: DType::I8RowScale,
                data,
            });
        }
    }
}

#[inline]
pub(crate) fn sigmoid(x: f32) -> f32 {
    if x >= 0.0 {
        let z = (-x).exp();
        1.0 / (1.0 + z)
    } else {
        let z = x.exp();
        z / (1.0 + z)
    }
}

#[inline]
pub(crate) fn silu(x: f32) -> f32 {
    x * sigmoid(x)
}

#[inline]
pub(crate) fn gated_lerp_weight(alpha_raw: f32) -> f32 {
    0.15 + 0.85 * sigmoid(alpha_raw)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn ring_swa_attend(
    q: &[f32],
    cache_k: &[f32],
    cache_v: &[f32],
    cache_len: usize,
    dim: usize,
    num_heads: usize,
    out: &mut [f32],
) {
    let hd = dim / num_heads;
    let scale = 1.0 / (hd as f32).sqrt();
    out.fill(0.0);
    if cache_len == 0 {
        return;
    }
    let mut scores = vec![0.0f32; cache_len];
    for h in 0..num_heads {
        let h_off = h * hd;
        let q_h = &q[h_off..h_off + hd];
        for (s, sc) in scores.iter_mut().enumerate() {
            let k_h = &cache_k[s * dim + h_off..s * dim + h_off + hd];
            *sc = dot_f32(q_h, k_h) * scale;
        }
        softmax_inplace(&mut scores);
        let o_h = &mut out[h_off..h_off + hd];
        for (s, &w) in scores.iter().enumerate() {
            let v_h = &cache_v[s * dim + h_off..s * dim + h_off + hd];
            for i in 0..hd {
                o_h[i] += w * v_h[i];
            }
        }
    }
}

pub(crate) const RMS_EPS: f32 = 1e-6;
