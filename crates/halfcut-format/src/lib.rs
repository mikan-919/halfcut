#![forbid(unsafe_code)]

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_FILE_SEQ: AtomicU64 = AtomicU64::new(0);

fn sibling_path(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub const HCPT_MAGIC: [u8; 8] = *b"HCPT03A1";
pub const HCPT_VERSION: u32 = 1;
pub const HCZBT_MAGIC: [u8; 8] = *b"HCZB03A1";

/// Maximum tensor rank accepted when decoding untrusted wire buffers.
const MAX_NDIM: usize = 64;

/// Standard 64-bit FNV-1a checksum.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[derive(Debug)]
pub enum FormatError {
    Io(io::Error),
    BadMagic,
    UnsupportedVersion(u32),
    ChecksumMismatch { expected: u64, actual: u64 },
    Truncated,
    InvalidShape(String),
    InvalidUtf8,
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::Io(err) => write!(f, "I/O error: {err}"),
            FormatError::BadMagic => write!(f, "invalid file magic"),
            FormatError::UnsupportedVersion(v) => write!(f, "unsupported format version: {v}"),
            FormatError::ChecksumMismatch { expected, actual } => write!(
                f,
                "checksum mismatch: expected {expected:#018x}, got {actual:#018x}"
            ),
            FormatError::Truncated => write!(f, "unexpected end of data"),
            FormatError::InvalidShape(msg) => write!(f, "invalid shape: {msg}"),
            FormatError::InvalidUtf8 => write!(f, "invalid UTF-8 string"),
        }
    }
}

impl std::error::Error for FormatError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            FormatError::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for FormatError {
    fn from(err: io::Error) -> Self {
        FormatError::Io(err)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum DType {
    F32 = 0,
    BF16 = 1,
    I8RowScale = 2,
}

impl DType {
    fn from_u8(v: u8) -> Result<Self, FormatError> {
        match v {
            0 => Ok(DType::F32),
            1 => Ok(DType::BF16),
            2 => Ok(DType::I8RowScale),
            other => Err(FormatError::InvalidShape(format!(
                "unknown tensor dtype tag: {other}"
            ))),
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Galois03aArchSpec {
    pub preset: String,
    pub d_byte: u32,
    pub h_byte: u32,
    pub ffn_byte: u32,
    pub n_byte_left: u32,
    pub n_byte_right: u32,
    pub d_trunk: u32,
    pub h_trunk: u32,
    pub h_mem: u32,
    pub ffn_outer: u32,
    pub ffn_core: u32,
    pub n_prelude: u32,
    pub n_core: u32,
    pub n_coda: u32,
    pub default_loops: u32,
    pub swa_trunk: u32,
    pub k_hyp: u32,
    pub r_prot: u32,
    pub r_fast: u32,
    pub arl_r_bridge: u32,
    pub arl_r_max: u32,
    pub rope_base: f32,
    pub dfa_penalty: f32,
}

impl Galois03aArchSpec {
    pub fn micro() -> Self {
        Self {
            preset: "micro-gradcheck".to_string(),
            d_byte: 32,
            h_byte: 1,
            ffn_byte: 48,
            n_byte_left: 1,
            n_byte_right: 2,
            d_trunk: 64,
            h_trunk: 2,
            h_mem: 2,
            ffn_outer: 96,
            ffn_core: 96,
            n_prelude: 1,
            n_core: 2,
            n_coda: 1,
            default_loops: 2,
            swa_trunk: 8,
            k_hyp: 4,
            r_prot: 8,
            r_fast: 16,
            arl_r_bridge: 8,
            arl_r_max: 3,
            rope_base: 10000.0,
            dfa_penalty: 12.0,
        }
    }

    pub fn mini_8m() -> Self {
        Self {
            preset: "mini-8m".to_string(),
            d_byte: 128,
            h_byte: 2,
            ffn_byte: 384,
            n_byte_left: 2,
            n_byte_right: 2,
            d_trunk: 256,
            h_trunk: 4,
            h_mem: 8,
            ffn_outer: 768,
            ffn_core: 1408,
            n_prelude: 1,
            n_core: 4,
            n_coda: 1,
            default_loops: 3,
            swa_trunk: 64,
            k_hyp: 4,
            r_prot: 16,
            r_fast: 32,
            arl_r_bridge: 32,
            arl_r_max: 4,
            rope_base: 10000.0,
            dfa_penalty: 12.0,
        }
    }

    pub fn engram_hd(&self) -> usize {
        ((self.d_byte as usize) / 4).clamp(8, 64)
    }

    pub fn validate(&self) -> Result<(), FormatError> {
        if self.d_trunk < 4 || !self.d_trunk.is_multiple_of(4) {
            return Err(FormatError::InvalidShape(format!(
                "d_trunk ({}) must be >= 4 and divisible by 4",
                self.d_trunk
            )));
        }
        if self.h_trunk == 0 || !self.d_trunk.is_multiple_of(self.h_trunk) {
            return Err(FormatError::InvalidShape(format!(
                "d_trunk ({}) must be divisible by h_trunk ({})",
                self.d_trunk, self.h_trunk
            )));
        }
        if self.d_byte == 0 || self.h_byte == 0 || !self.d_byte.is_multiple_of(self.h_byte) {
            return Err(FormatError::InvalidShape(format!(
                "d_byte ({}) must be > 0 and divisible by h_byte ({})",
                self.d_byte, self.h_byte
            )));
        }
        if self.k_hyp < 1 {
            return Err(FormatError::InvalidShape(format!(
                "k_hyp ({}) must be >= 1",
                self.k_hyp
            )));
        }
        Ok(())
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TensorRecord {
    pub name: String,
    pub shape: Vec<usize>,
    pub dtype: DType,
    pub data: Vec<u8>,
}

fn checked_numel(shape: &[usize]) -> Result<usize, FormatError> {
    shape
        .iter()
        .try_fold(1usize, |acc, &d| acc.checked_mul(d))
        .ok_or_else(|| FormatError::InvalidShape(format!("shape overflow: {shape:?}")))
}

fn f32_to_bf16_rne(x: f32) -> u16 {
    let bits = x.to_bits();
    if x.is_nan() {
        return ((bits >> 16) | 0x0040) as u16;
    }
    let rounding_bias = 0x7fff_u32 + ((bits >> 16) & 1);
    (bits.wrapping_add(rounding_bias) >> 16) as u16
}

fn bf16_to_f32(b: u16) -> f32 {
    f32::from_bits((b as u32) << 16)
}

impl TensorRecord {
    pub fn numel(&self) -> usize {
        self.shape
            .iter()
            .try_fold(1usize, |acc, &d| acc.checked_mul(d))
            .unwrap_or(0)
    }

    pub fn from_f32(name: impl Into<String>, shape: Vec<usize>, vals: &[f32]) -> Self {
        let expected = checked_numel(&shape).expect("shape element count overflow");
        assert_eq!(vals.len(), expected);
        let mut data = Vec::with_capacity(vals.len() * 4);
        for &v in vals {
            data.extend_from_slice(&v.to_le_bytes());
        }
        Self {
            name: name.into(),
            shape,
            dtype: DType::F32,
            data,
        }
    }

    pub fn from_f32_as_bf16(name: impl Into<String>, shape: Vec<usize>, vals: &[f32]) -> Self {
        let expected = checked_numel(&shape).expect("shape element count overflow");
        assert_eq!(vals.len(), expected);
        let mut data = Vec::with_capacity(vals.len() * 2);
        for &v in vals {
            data.extend_from_slice(&f32_to_bf16_rne(v).to_le_bytes());
        }
        Self {
            name: name.into(),
            shape,
            dtype: DType::BF16,
            data,
        }
    }

    pub fn from_f32_as_i8_rowwise(
        name: impl Into<String>,
        rows: usize,
        cols: usize,
        vals: &[f32],
    ) -> Self {
        let expected = rows.checked_mul(cols).expect("matrix shape overflow");
        assert_eq!(vals.len(), expected);
        let total_bytes = rows
            .checked_mul(4)
            .and_then(|s| s.checked_add(expected))
            .expect("i8 rowwise buffer size overflow");
        let mut data = Vec::with_capacity(total_bytes);

        let mut scales = Vec::with_capacity(rows);
        for r in 0..rows {
            let row = &vals[r * cols..(r + 1) * cols];
            let mut max_abs = 0.0_f32;
            for &v in row {
                let a = v.abs();
                if a > max_abs {
                    max_abs = a;
                }
            }
            let scale = if max_abs == 0.0 { 0.0 } else { max_abs / 127.0 };
            scales.push(scale);
            data.extend_from_slice(&scale.to_le_bytes());
        }

        for (r, &scale) in scales.iter().enumerate() {
            let row = &vals[r * cols..(r + 1) * cols];
            if scale == 0.0 {
                data.resize(data.len() + cols, 0u8);
            } else {
                for &v in row {
                    let q = (v / scale).round().clamp(-127.0, 127.0) as i8;
                    data.push(q as u8);
                }
            }
        }

        Self {
            name: name.into(),
            shape: vec![rows, cols],
            dtype: DType::I8RowScale,
            data,
        }
    }

    pub fn decode_to_f32(&self) -> Result<Vec<f32>, FormatError> {
        let numel = checked_numel(&self.shape)?;
        match self.dtype {
            DType::F32 => {
                let expected = numel.checked_mul(4).ok_or_else(|| {
                    FormatError::InvalidShape("F32 byte length overflow".to_string())
                })?;
                if self.data.len() != expected {
                    return Err(FormatError::InvalidShape(format!(
                        "tensor '{}': expected {expected} F32 bytes for shape {:?}, got {}",
                        self.name,
                        self.shape,
                        self.data.len()
                    )));
                }
                let mut out = Vec::with_capacity(numel);
                for &chunk in self.data.as_chunks::<4>().0 {
                    out.push(f32::from_le_bytes(chunk));
                }
                Ok(out)
            }
            DType::BF16 => {
                let expected = numel.checked_mul(2).ok_or_else(|| {
                    FormatError::InvalidShape("BF16 byte length overflow".to_string())
                })?;
                if self.data.len() != expected {
                    return Err(FormatError::InvalidShape(format!(
                        "tensor '{}': expected {expected} BF16 bytes for shape {:?}, got {}",
                        self.name,
                        self.shape,
                        self.data.len()
                    )));
                }
                let mut out = Vec::with_capacity(numel);
                for &chunk in self.data.as_chunks::<2>().0 {
                    out.push(bf16_to_f32(u16::from_le_bytes(chunk)));
                }
                Ok(out)
            }
            DType::I8RowScale => {
                if self.shape.len() != 2 {
                    return Err(FormatError::InvalidShape(format!(
                        "tensor '{}': I8RowScale requires 2D shape, got {:?}",
                        self.name, self.shape
                    )));
                }
                let rows = self.shape[0];
                let cols = self.shape[1];
                let scales_bytes = rows.checked_mul(4).ok_or_else(|| {
                    FormatError::InvalidShape("I8RowScale scales byte length overflow".to_string())
                })?;
                let expected = scales_bytes.checked_add(numel).ok_or_else(|| {
                    FormatError::InvalidShape("I8RowScale byte length overflow".to_string())
                })?;
                if self.data.len() != expected {
                    return Err(FormatError::InvalidShape(format!(
                        "tensor '{}': expected {expected} I8RowScale bytes for shape {:?}, got {}",
                        self.name,
                        self.shape,
                        self.data.len()
                    )));
                }
                let (scale_bytes, q_bytes) = self.data.split_at(scales_bytes);
                let mut out = Vec::with_capacity(numel);
                for r in 0..rows {
                    let off = r * 4;
                    let scale = f32::from_le_bytes([
                        scale_bytes[off],
                        scale_bytes[off + 1],
                        scale_bytes[off + 2],
                        scale_bytes[off + 3],
                    ]);
                    let row_q = &q_bytes[r * cols..(r + 1) * cols];
                    for &qb in row_q {
                        out.push((qb as i8 as f32) * scale);
                    }
                }
                Ok(out)
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct HcptBundle {
    pub spec: Galois03aArchSpec,
    pub step: u64,
    pub val_bpb: f64,
    pub tensors: Vec<TensorRecord>,
}

impl HcptBundle {
    pub fn get(&self, name: &str) -> Option<&TensorRecord> {
        self.tensors.iter().find(|t| t.name == name)
    }

    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        self.spec.validate()?;
        let mut buf = Vec::new();
        buf.extend_from_slice(&HCPT_MAGIC);
        buf.extend_from_slice(&HCPT_VERSION.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&self.step.to_le_bytes());
        buf.extend_from_slice(&self.val_bpb.to_le_bytes());
        write_str(&mut buf, &self.spec.preset)?;
        let u32_fields: [u32; 20] = [
            self.spec.d_byte,
            self.spec.h_byte,
            self.spec.ffn_byte,
            self.spec.n_byte_left,
            self.spec.n_byte_right,
            self.spec.d_trunk,
            self.spec.h_trunk,
            self.spec.h_mem,
            self.spec.ffn_outer,
            self.spec.ffn_core,
            self.spec.n_prelude,
            self.spec.n_core,
            self.spec.n_coda,
            self.spec.default_loops,
            self.spec.swa_trunk,
            self.spec.k_hyp,
            self.spec.r_prot,
            self.spec.r_fast,
            self.spec.arl_r_bridge,
            self.spec.arl_r_max,
        ];
        for v in u32_fields {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&self.spec.rope_base.to_le_bytes());
        buf.extend_from_slice(&self.spec.dfa_penalty.to_le_bytes());
        let n_tensors = u32::try_from(self.tensors.len())
            .map_err(|_| FormatError::InvalidShape("tensor count exceeds u32::MAX".to_string()))?;
        buf.extend_from_slice(&n_tensors.to_le_bytes());
        for t in &self.tensors {
            write_tensor(&mut buf, t)?;
        }
        let hash = fnv1a64(&buf);
        buf.extend_from_slice(&hash.to_le_bytes());
        Ok(buf)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        let payload = verify_and_strip_footer(bytes, &HCPT_MAGIC)?;
        let mut cur = Cursor::new(payload);
        let _ = cur.read_bytes(8)?;
        let version = cur.read_u32()?;
        if version != HCPT_VERSION {
            return Err(FormatError::UnsupportedVersion(version));
        }
        let _flags = cur.read_u32()?;
        let step = cur.read_u64()?;
        let val_bpb = cur.read_f64()?;
        let preset = cur.read_string()?;

        let d_byte = cur.read_u32()?;
        let h_byte = cur.read_u32()?;
        let ffn_byte = cur.read_u32()?;
        let n_byte_left = cur.read_u32()?;
        let n_byte_right = cur.read_u32()?;
        let d_trunk = cur.read_u32()?;
        let h_trunk = cur.read_u32()?;
        let h_mem = cur.read_u32()?;
        let ffn_outer = cur.read_u32()?;
        let ffn_core = cur.read_u32()?;
        let n_prelude = cur.read_u32()?;
        let n_core = cur.read_u32()?;
        let n_coda = cur.read_u32()?;
        let default_loops = cur.read_u32()?;
        let swa_trunk = cur.read_u32()?;
        let k_hyp = cur.read_u32()?;
        let r_prot = cur.read_u32()?;
        let r_fast = cur.read_u32()?;
        let arl_r_bridge = cur.read_u32()?;
        let arl_r_max = cur.read_u32()?;
        let rope_base = cur.read_f32()?;
        let dfa_penalty = cur.read_f32()?;

        let spec = Galois03aArchSpec {
            preset,
            d_byte,
            h_byte,
            ffn_byte,
            n_byte_left,
            n_byte_right,
            d_trunk,
            h_trunk,
            h_mem,
            ffn_outer,
            ffn_core,
            n_prelude,
            n_core,
            n_coda,
            default_loops,
            swa_trunk,
            k_hyp,
            r_prot,
            r_fast,
            arl_r_bridge,
            arl_r_max,
            rope_base,
            dfa_penalty,
        };
        spec.validate()?;

        let n_tensors = cur.read_u32()? as usize;
        let min_bytes = n_tensors.checked_mul(17).ok_or(FormatError::Truncated)?;
        if min_bytes > cur.remaining() {
            return Err(FormatError::Truncated);
        }
        let mut tensors = Vec::with_capacity(n_tensors);
        for _ in 0..n_tensors {
            tensors.push(read_tensor(&mut cur)?);
        }
        if cur.remaining() != 0 {
            return Err(FormatError::InvalidShape(format!(
                "trailing unparsed bytes: {}",
                cur.remaining()
            )));
        }

        Ok(Self {
            spec,
            step,
            val_bpb,
            tensors,
        })
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), FormatError> {
        let encoded = self.encode()?;
        fs::write(path, encoded)?;
        Ok(())
    }

    pub fn load_from_file(path: &Path) -> Result<Self, FormatError> {
        let bytes = fs::read(path)?;
        Self::decode(&bytes)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZbtSessionDelta {
    pub preset: String,
    pub r_fast: u32,
    pub commit_count: u64,
    pub adapters: Vec<TensorRecord>,
}

impl ZbtSessionDelta {
    pub fn encode(&self) -> Result<Vec<u8>, FormatError> {
        let mut buf = Vec::new();
        buf.extend_from_slice(&HCZBT_MAGIC);
        buf.extend_from_slice(&HCPT_VERSION.to_le_bytes());
        write_str(&mut buf, &self.preset)?;
        buf.extend_from_slice(&self.r_fast.to_le_bytes());
        buf.extend_from_slice(&self.commit_count.to_le_bytes());
        let n_adapters = u32::try_from(self.adapters.len())
            .map_err(|_| FormatError::InvalidShape("adapter count exceeds u32::MAX".to_string()))?;
        buf.extend_from_slice(&n_adapters.to_le_bytes());
        for a in &self.adapters {
            write_tensor(&mut buf, a)?;
        }
        let hash = fnv1a64(&buf);
        buf.extend_from_slice(&hash.to_le_bytes());
        Ok(buf)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, FormatError> {
        let payload = verify_and_strip_footer(bytes, &HCZBT_MAGIC)?;
        let mut cur = Cursor::new(payload);
        let _ = cur.read_bytes(8)?;
        let version = cur.read_u32()?;
        if version != HCPT_VERSION {
            return Err(FormatError::UnsupportedVersion(version));
        }
        let preset = cur.read_string()?;
        let r_fast = cur.read_u32()?;
        let commit_count = cur.read_u64()?;
        let n_adapters = cur.read_u32()? as usize;
        let min_bytes = n_adapters.checked_mul(17).ok_or(FormatError::Truncated)?;
        if min_bytes > cur.remaining() {
            return Err(FormatError::Truncated);
        }
        let mut adapters = Vec::with_capacity(n_adapters);
        for _ in 0..n_adapters {
            adapters.push(read_tensor(&mut cur)?);
        }
        if cur.remaining() != 0 {
            return Err(FormatError::InvalidShape(format!(
                "trailing unparsed bytes: {}",
                cur.remaining()
            )));
        }
        Ok(Self {
            preset,
            r_fast,
            commit_count,
            adapters,
        })
    }

    pub fn save_to_file(&self, path: &Path) -> Result<(), FormatError> {
        let encoded = self.encode()?;
        let bak_path = sibling_path(path, ".bak");
        if path.exists() {
            let existing_valid = fs::read(path)
                .ok()
                .and_then(|bytes| Self::decode(&bytes).ok())
                .is_some();
            if existing_valid || !bak_path.exists() {
                fs::copy(path, &bak_path)?;
            }
        }

        let pid = std::process::id();
        let (tmp_path, mut tmp_file) = loop {
            let seq = TMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = sibling_path(path, &format!(".tmp-{pid}-{seq}"));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(f) => break (candidate, f),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(FormatError::Io(e)),
            }
        };

        if let Err(e) = tmp_file.write_all(&encoded).and_then(|()| tmp_file.sync_all()) {
            drop(tmp_file);
            let _ = fs::remove_file(&tmp_path);
            return Err(FormatError::Io(e));
        }
        drop(tmp_file);

        if let Err(rename_err) = fs::rename(&tmp_path, path) {
            if cfg!(windows) && path.exists() {
                let prev_path = sibling_path(path, ".prev");
                let _ = fs::remove_file(&prev_path);
                if let Err(e) = fs::rename(path, &prev_path) {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(FormatError::Io(e));
                }
                match fs::rename(&tmp_path, path) {
                    Ok(()) => {
                        let _ = fs::remove_file(&prev_path);
                    }
                    Err(e) => {
                        let _ = fs::rename(&prev_path, path);
                        let _ = fs::remove_file(&tmp_path);
                        return Err(FormatError::Io(e));
                    }
                }
            } else {
                let _ = fs::remove_file(&tmp_path);
                return Err(FormatError::Io(rename_err));
            }
        }

        #[cfg(unix)]
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
            && let Ok(dir) = fs::File::open(parent)
        {
            let _ = dir.sync_all();
        }

        Ok(())
    }

    pub fn load_from_file(path: &Path) -> Result<Self, FormatError> {
        let bytes = fs::read(path)?;
        Self::decode(&bytes)
    }

    pub fn load_from_file_or_backup(path: &Path) -> Result<Option<Self>, FormatError> {
        let bak_path = sibling_path(path, ".bak");
        let main_exists = match Self::load_from_file(path) {
            Ok(delta) => return Ok(Some(delta)),
            Err(FormatError::Io(e)) if e.kind() == io::ErrorKind::NotFound => false,
            Err(FormatError::Io(e)) => return Err(FormatError::Io(e)),
            Err(_) => true,
        };

        if let Ok(backup) = Self::load_from_file(&bak_path) {
            return Ok(Some(backup));
        }

        if main_exists {
            let corrupt_path = sibling_path(path, ".corrupt");
            let _ = fs::remove_file(&corrupt_path);
            let _ = fs::rename(path, &corrupt_path);
        }

        Ok(None)
    }
}

fn verify_and_strip_footer<'a>(
    bytes: &'a [u8],
    expected_magic: &[u8; 8],
) -> Result<&'a [u8], FormatError> {
    if bytes.len() < 8 {
        return Err(FormatError::Truncated);
    }
    if &bytes[0..8] != expected_magic {
        return Err(FormatError::BadMagic);
    }
    if bytes.len() < 20 {
        return Err(FormatError::Truncated);
    }
    let payload_end = bytes.len() - 8;
    let payload = &bytes[..payload_end];
    let footer_bytes: [u8; 8] = [
        bytes[payload_end],
        bytes[payload_end + 1],
        bytes[payload_end + 2],
        bytes[payload_end + 3],
        bytes[payload_end + 4],
        bytes[payload_end + 5],
        bytes[payload_end + 6],
        bytes[payload_end + 7],
    ];
    let expected = u64::from_le_bytes(footer_bytes);
    let actual = fnv1a64(payload);
    if expected != actual {
        return Err(FormatError::ChecksumMismatch { expected, actual });
    }
    Ok(payload)
}

fn write_str(buf: &mut Vec<u8>, s: &str) -> Result<(), FormatError> {
    let len = u32::try_from(s.len())
        .map_err(|_| FormatError::InvalidShape("string length exceeds u32::MAX".to_string()))?;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
    Ok(())
}

fn write_tensor(buf: &mut Vec<u8>, t: &TensorRecord) -> Result<(), FormatError> {
    write_str(buf, &t.name)?;
    let ndim = u32::try_from(t.shape.len())
        .map_err(|_| FormatError::InvalidShape("tensor ndim exceeds u32::MAX".to_string()))?;
    buf.extend_from_slice(&ndim.to_le_bytes());
    for &d in &t.shape {
        buf.extend_from_slice(&(d as u64).to_le_bytes());
    }
    buf.push(t.dtype as u8);
    let data_len = t.data.len() as u64;
    buf.extend_from_slice(&data_len.to_le_bytes());
    buf.extend_from_slice(&t.data);
    Ok(())
}

fn read_tensor(cur: &mut Cursor<'_>) -> Result<TensorRecord, FormatError> {
    let name = cur.read_string()?;
    let ndim_u32 = cur.read_u32()?;
    let ndim = usize::try_from(ndim_u32).map_err(|_| FormatError::Truncated)?;
    if ndim > MAX_NDIM {
        return Err(FormatError::InvalidShape(format!(
            "tensor '{name}': ndim {ndim} exceeds maximum {MAX_NDIM}"
        )));
    }
    let dims_bytes = ndim.checked_mul(8).ok_or(FormatError::Truncated)?;
    if dims_bytes > cur.remaining() {
        return Err(FormatError::Truncated);
    }
    let mut shape = Vec::with_capacity(ndim);
    for _ in 0..ndim {
        let d_u64 = cur.read_u64()?;
        let d = usize::try_from(d_u64).map_err(|_| {
            FormatError::InvalidShape(format!(
                "tensor '{name}': dimension {d_u64} overflows usize"
            ))
        })?;
        shape.push(d);
    }
    let dtype_byte = cur.read_u8()?;
    let dtype = DType::from_u8(dtype_byte)?;
    let data_len_u64 = cur.read_u64()?;
    let data_len = usize::try_from(data_len_u64).map_err(|_| FormatError::Truncated)?;
    if data_len > cur.remaining() {
        return Err(FormatError::Truncated);
    }
    let data = cur.read_bytes(data_len)?.to_vec();

    let numel = checked_numel(&shape)?;
    match dtype {
        DType::F32 => {
            let expected = numel.checked_mul(4).ok_or_else(|| {
                FormatError::InvalidShape(format!("tensor '{name}': F32 size overflow"))
            })?;
            if data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "tensor '{name}': expected {expected} F32 bytes, got {}",
                    data.len()
                )));
            }
        }
        DType::BF16 => {
            let expected = numel.checked_mul(2).ok_or_else(|| {
                FormatError::InvalidShape(format!("tensor '{name}': BF16 size overflow"))
            })?;
            if data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "tensor '{name}': expected {expected} BF16 bytes, got {}",
                    data.len()
                )));
            }
        }
        DType::I8RowScale => {
            if shape.len() != 2 {
                return Err(FormatError::InvalidShape(format!(
                    "tensor '{name}': I8RowScale requires 2D shape, got {shape:?}"
                )));
            }
            let scales_bytes = shape[0].checked_mul(4).ok_or_else(|| {
                FormatError::InvalidShape(format!("tensor '{name}': I8RowScale scales overflow"))
            })?;
            let expected = scales_bytes.checked_add(numel).ok_or_else(|| {
                FormatError::InvalidShape(format!("tensor '{name}': I8RowScale size overflow"))
            })?;
            if data.len() != expected {
                return Err(FormatError::InvalidShape(format!(
                    "tensor '{name}': expected {expected} I8RowScale bytes, got {}",
                    data.len()
                )));
            }
        }
    }

    Ok(TensorRecord {
        name,
        shape,
        dtype,
        data,
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], FormatError> {
        let end = self.pos.checked_add(n).ok_or(FormatError::Truncated)?;
        if end > self.bytes.len() {
            return Err(FormatError::Truncated);
        }
        let slice = &self.bytes[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    fn read_u8(&mut self) -> Result<u8, FormatError> {
        Ok(self.read_bytes(1)?[0])
    }

    fn read_u32(&mut self) -> Result<u32, FormatError> {
        let b = self.read_bytes(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_u64(&mut self) -> Result<u64, FormatError> {
        let b = self.read_bytes(8)?;
        Ok(u64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_f32(&mut self) -> Result<f32, FormatError> {
        let b = self.read_bytes(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f64(&mut self) -> Result<f64, FormatError> {
        let b = self.read_bytes(8)?;
        Ok(f64::from_le_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }

    fn read_string(&mut self) -> Result<String, FormatError> {
        let len_u32 = self.read_u32()?;
        let len = usize::try_from(len_u32).map_err(|_| FormatError::Truncated)?;
        let slice = self.read_bytes(len)?;
        std::str::from_utf8(slice)
            .map(|s| s.to_string())
            .map_err(|_| FormatError::InvalidUtf8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "halfcut_format_{tag}_{}_{nanos}.bin",
            std::process::id()
        ))
    }

    #[test]
    fn fnv1a64_known_vectors() {
        assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
        assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x85944171f73967e8);
    }

    #[test]
    fn arch_specs_validate_and_engram_hd() {
        let micro = Galois03aArchSpec::micro();
        assert!(micro.validate().is_ok());
        assert_eq!(micro.engram_hd(), 8);

        let mini = Galois03aArchSpec::mini_8m();
        assert!(mini.validate().is_ok());
        assert_eq!(mini.engram_hd(), 32);

        let mut bad = micro.clone();
        bad.d_trunk = 6;
        assert!(bad.validate().is_err());

        let mut bad = micro.clone();
        bad.h_trunk = 3;
        assert!(bad.validate().is_err());

        let mut bad = micro.clone();
        bad.h_byte = 0;
        assert!(bad.validate().is_err());

        let mut bad = micro;
        bad.k_hyp = 0;
        assert!(bad.validate().is_err());
    }

    #[test]
    fn hcpt_roundtrip_f32_bf16_i8_rowscale() {
        let f32_vals: Vec<f32> = vec![0.0, -1.5, 2.25, std::f32::consts::PI, -42.5, 100.0];
        let bf16_vals: Vec<f32> = vec![1.0, -2.5, 0.33333334, 12.75, -0.001953125, 65504.0];
        let i8_vals: Vec<f32> = vec![
            0.0, 0.0, 0.0, 0.0, -12.7, 0.0, 6.35, 12.7, -1.23, 0.45, 0.89, -0.11,
        ];

        let bundle = HcptBundle {
            spec: Galois03aArchSpec::micro(),
            step: 12345,
            val_bpb: 1.23456789,
            tensors: vec![
                TensorRecord::from_f32("w_f32", vec![2, 3], &f32_vals),
                TensorRecord::from_f32_as_bf16("w_bf16", vec![2, 3], &bf16_vals),
                TensorRecord::from_f32_as_i8_rowwise("w_i8", 3, 4, &i8_vals),
            ],
        };

        let encoded = bundle.encode().unwrap();
        let decoded = HcptBundle::decode(&encoded).unwrap();
        assert_eq!(decoded.spec, bundle.spec);
        assert_eq!(decoded.step, 12345);
        assert!((decoded.val_bpb - 1.23456789).abs() < 1e-12);
        assert_eq!(decoded.tensors.len(), 3);
        assert_eq!(
            decoded.get("w_f32").unwrap().decode_to_f32().unwrap(),
            f32_vals
        );
    }

    #[test]
    fn bf16_round_to_nearest_even_ties() {
        let even_tie = f32::from_bits(0x3f80_8000);
        assert_eq!(f32_to_bf16_rne(even_tie), 0x3f80);
        let odd_tie = f32::from_bits(0x3f81_8000);
        assert_eq!(f32_to_bf16_rne(odd_tie), 0x3f82);
        assert_eq!(f32_to_bf16_rne(f32::INFINITY), 0x7f80);
        assert_eq!(f32_to_bf16_rne(f32::NEG_INFINITY), 0xff80);
        assert!(bf16_to_f32(f32_to_bf16_rne(f32::NAN)).is_nan());
    }

    #[test]
    fn corrupt_magic_and_truncated_and_checksum() {
        let bundle = HcptBundle {
            spec: Galois03aArchSpec::micro(),
            step: 7,
            val_bpb: 2.5,
            tensors: vec![TensorRecord::from_f32("t", vec![2], &[1.0, 2.0])],
        };
        let encoded = bundle.encode().unwrap();
        let mut bad_magic = encoded.clone();
        bad_magic[0] ^= 0xff;
        assert!(matches!(
            HcptBundle::decode(&bad_magic),
            Err(FormatError::BadMagic)
        ));
        let mut flipped = encoded.clone();
        let mid = encoded.len() / 2;
        flipped[mid] ^= 0x01;
        assert!(matches!(
            HcptBundle::decode(&flipped),
            Err(FormatError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn oversized_allocation_guard() {
        let spec = Galois03aArchSpec::micro();
        let mut buf = Vec::new();
        buf.extend_from_slice(&HCPT_MAGIC);
        buf.extend_from_slice(&HCPT_VERSION.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes());
        buf.extend_from_slice(&0.0f64.to_le_bytes());
        write_str(&mut buf, &spec.preset).unwrap();
        let u32_fields: [u32; 20] = [
            spec.d_byte,
            spec.h_byte,
            spec.ffn_byte,
            spec.n_byte_left,
            spec.n_byte_right,
            spec.d_trunk,
            spec.h_trunk,
            spec.h_mem,
            spec.ffn_outer,
            spec.ffn_core,
            spec.n_prelude,
            spec.n_core,
            spec.n_coda,
            spec.default_loops,
            spec.swa_trunk,
            spec.k_hyp,
            spec.r_prot,
            spec.r_fast,
            spec.arl_r_bridge,
            spec.arl_r_max,
        ];
        for v in u32_fields {
            buf.extend_from_slice(&v.to_le_bytes());
        }
        buf.extend_from_slice(&spec.rope_base.to_le_bytes());
        buf.extend_from_slice(&spec.dfa_penalty.to_le_bytes());
        buf.extend_from_slice(&u32::MAX.to_le_bytes());
        let h = fnv1a64(&buf);
        buf.extend_from_slice(&h.to_le_bytes());
        assert!(matches!(
            HcptBundle::decode(&buf),
            Err(FormatError::Truncated)
        ));
    }

    #[test]
    fn zbt_session_delta_file_roundtrip() {
        let delta = ZbtSessionDelta {
            preset: "mini-8m".to_string(),
            r_fast: 32,
            commit_count: 42,
            adapters: vec![TensorRecord::from_f32(
                "fast.a",
                vec![2, 3],
                &[0.1, -0.2, 0.3, -0.4, 0.5, -0.6],
            )],
        };
        let path = temp_path("zbt");
        delta.save_to_file(&path).unwrap();
        let loaded = ZbtSessionDelta::load_from_file(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.commit_count, 42);
    }

    #[test]
    fn hcpt_file_roundtrip() {
        let bundle = HcptBundle {
            spec: Galois03aArchSpec::mini_8m(),
            step: 99,
            val_bpb: 0.9876,
            tensors: vec![TensorRecord::from_f32(
                "emb",
                vec![4],
                &[1.0, 2.0, 3.0, 4.0],
            )],
        };
        let path = temp_path("hcpt");
        bundle.save_to_file(&path).unwrap();
        let loaded = HcptBundle::load_from_file(&path).unwrap();
        let _ = fs::remove_file(&path);
        assert_eq!(loaded.step, 99);
    }

    #[test]
    fn zbt_atomic_save_creates_backup_and_leaves_no_tmp() {
        let d1 = ZbtSessionDelta {
            preset: "micro-gradcheck".to_string(),
            r_fast: 16,
            commit_count: 1,
            adapters: vec![TensorRecord::from_f32("a", vec![2], &[1.0, 2.0])],
        };
        let d2 = ZbtSessionDelta {
            preset: "micro-gradcheck".to_string(),
            r_fast: 16,
            commit_count: 2,
            adapters: vec![TensorRecord::from_f32("a", vec![2], &[3.0, 4.0])],
        };
        let dir = temp_path("zbt_atomic_dir");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("user_zbt.hczbt");
        let bak_path = sibling_path(&path, ".bak");

        d1.save_to_file(&path).unwrap();
        assert!(!bak_path.exists());
        d2.save_to_file(&path).unwrap();
        assert!(bak_path.exists());

        let loaded_main = ZbtSessionDelta::load_from_file(&path).unwrap();
        let loaded_bak = ZbtSessionDelta::load_from_file(&bak_path).unwrap();
        assert_eq!(loaded_main.commit_count, 2);
        assert_eq!(loaded_bak.commit_count, 1);

        let entries: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(!entries.iter().any(|n| n.contains(".tmp-")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn zbt_load_or_backup_recovers_and_quarantines_corrupt() {
        let d1 = ZbtSessionDelta {
            preset: "micro-gradcheck".to_string(),
            r_fast: 16,
            commit_count: 10,
            adapters: vec![TensorRecord::from_f32("a", vec![2], &[1.0, 2.0])],
        };
        let d2 = ZbtSessionDelta {
            preset: "micro-gradcheck".to_string(),
            r_fast: 16,
            commit_count: 20,
            adapters: vec![TensorRecord::from_f32("a", vec![2], &[3.0, 4.0])],
        };
        let dir = temp_path("zbt_recover_dir");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("user_zbt.hczbt");
        let bak_path = sibling_path(&path, ".bak");
        let corrupt_path = sibling_path(&path, ".corrupt");

        // Missing file -> Ok(None)
        assert!(ZbtSessionDelta::load_from_file_or_backup(&path)
            .unwrap()
            .is_none());

        // Valid save twice -> main=20, bak=10
        d1.save_to_file(&path).unwrap();
        d2.save_to_file(&path).unwrap();

        // Corrupt main -> recovers from .bak (commit_count=10)
        fs::write(&path, b"corrupted-main").unwrap();
        let recovered = ZbtSessionDelta::load_from_file_or_backup(&path)
            .unwrap()
            .expect("should recover from backup");
        assert_eq!(recovered.commit_count, 10);

        // Next save must NOT overwrite good .bak with corrupt main
        let d3 = ZbtSessionDelta {
            preset: "micro-gradcheck".to_string(),
            r_fast: 16,
            commit_count: 30,
            adapters: vec![TensorRecord::from_f32("a", vec![2], &[5.0, 6.0])],
        };
        d3.save_to_file(&path).unwrap();
        assert_eq!(ZbtSessionDelta::load_from_file(&bak_path).unwrap().commit_count, 10);
        assert_eq!(ZbtSessionDelta::load_from_file(&path).unwrap().commit_count, 30);

        // Corrupt both main and .bak -> renames main to .corrupt and returns Ok(None)
        fs::write(&path, b"corrupted-main-2").unwrap();
        fs::write(&bak_path, b"corrupted-bak").unwrap();
        assert!(ZbtSessionDelta::load_from_file_or_backup(&path)
            .unwrap()
            .is_none());
        assert!(!path.exists());
        assert!(corrupt_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
