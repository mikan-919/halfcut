//! Fixed-capacity O(1) streaming session state and snapshot types for `HalfcutEngine`.

use halfcut_dfa::{MAX_B_PER_WORD, SubwordCutter};
use halfcut_format::Galois03aArchSpec;

pub const BYTE_LEFT_WINDOW: usize = 4;
pub const BYTE_RIGHT_WINDOW: usize = 6;
pub const UMES_HEADS: usize = 4;
pub const UMES_SLOTS: usize = 32;
pub const UMES_HD: usize = 16;
pub const UMES_TOTAL_DIM: usize = UMES_HEADS * UMES_HD;
pub const UMES_BANK_LEN: usize = UMES_HEADS * UMES_SLOTS * UMES_HD;

pub const NUM_MEM_EXPERTS: usize = 4;
pub const MEM_KV_SLOTS: usize = 16;
pub const MEM_HEAD_DIM: usize = 16;
pub const MAX_LOOP_EMBS: usize = 6;

#[derive(Clone, Debug)]
pub struct RingKvCache {
    pub window: usize,
    pub dim: usize,
    pub k: Vec<f32>,
    pub v: Vec<f32>,
    pub pos: Vec<usize>,
    pub write_idx: usize,
    pub len: usize,
}

impl RingKvCache {
    pub fn new(window: usize, dim: usize) -> Self {
        let cap = window.max(1);
        Self {
            window: cap,
            dim,
            k: vec![0.0; cap * dim],
            v: vec![0.0; cap * dim],
            pos: vec![0; cap],
            write_idx: 0,
            len: 0,
        }
    }

    pub fn reset(&mut self) {
        self.k.fill(0.0);
        self.v.fill(0.0);
        self.pos.fill(0);
        self.write_idx = 0;
        self.len = 0;
    }

    pub fn push(&mut self, k_vec: &[f32], v_vec: &[f32], pos: usize) {
        let idx = self.write_idx;
        let off = idx * self.dim;
        self.k[off..off + self.dim].copy_from_slice(k_vec);
        self.v[off..off + self.dim].copy_from_slice(v_vec);
        self.pos[idx] = pos;
        self.write_idx = (idx + 1) % self.window;
        if self.len < self.window {
            self.len += 1;
        }
    }

    pub fn byte_size(&self) -> usize {
        (self.k.len() + self.v.len()) * core::mem::size_of::<f32>()
            + self.pos.len() * core::mem::size_of::<usize>()
            + 4 * core::mem::size_of::<usize>()
    }
}

#[derive(Clone, Debug)]
pub struct UmesKvState {
    pub k: Vec<f32>,
    pub v: Vec<f32>,
    pub write_slot: [usize; UMES_HEADS],
}

impl UmesKvState {
    pub fn new(init_k: &[f32], init_v: &[f32]) -> Self {
        let mut s = Self {
            k: vec![0.0; UMES_BANK_LEN],
            v: vec![0.0; UMES_BANK_LEN],
            write_slot: [0; UMES_HEADS],
        };
        s.reset(init_k, init_v);
        s
    }

    pub fn reset(&mut self, init_k: &[f32], init_v: &[f32]) {
        self.k.fill(0.0);
        self.v.fill(0.0);
        let nk = init_k.len().min(UMES_BANK_LEN);
        let nv = init_v.len().min(UMES_BANK_LEN);
        self.k[..nk].copy_from_slice(&init_k[..nk]);
        self.v[..nv].copy_from_slice(&init_v[..nv]);
        self.write_slot = [0; UMES_HEADS];
    }

    pub fn byte_size(&self) -> usize {
        (self.k.len() + self.v.len()) * core::mem::size_of::<f32>()
            + core::mem::size_of::<[usize; UMES_HEADS]>()
    }
}

#[derive(Clone, Debug)]
pub struct TrunkMemoryBank {
    pub h_mem: usize,
    pub mem_hd: usize,
    pub fast_kv_k: Vec<f32>,
    pub fast_kv_v: Vec<f32>,
    pub slow_kv_k: Vec<f32>,
    pub slow_kv_v: Vec<f32>,
    pub fast_write_slot: usize,
    pub slow_write_slot: usize,
    pub fast_delta: Vec<f32>,
    pub slow_delta: Vec<f32>,
}

impl TrunkMemoryBank {
    pub fn new(h_mem: usize) -> Self {
        let hm = h_mem.max(1);
        let hd = MEM_HEAD_DIM;
        let kv_len = hm * MEM_KV_SLOTS * hd;
        let mat_len = hm * hd * hd;
        Self {
            h_mem: hm,
            mem_hd: hd,
            fast_kv_k: vec![0.0; kv_len],
            fast_kv_v: vec![0.0; kv_len],
            slow_kv_k: vec![0.0; kv_len],
            slow_kv_v: vec![0.0; kv_len],
            fast_write_slot: 0,
            slow_write_slot: 0,
            fast_delta: vec![0.0; mat_len],
            slow_delta: vec![0.0; mat_len],
        }
    }

    pub fn reset(&mut self) {
        self.fast_kv_k.fill(0.0);
        self.fast_kv_v.fill(0.0);
        self.slow_kv_k.fill(0.0);
        self.slow_kv_v.fill(0.0);
        self.fast_write_slot = 0;
        self.slow_write_slot = 0;
        self.fast_delta.fill(0.0);
        self.slow_delta.fill(0.0);
    }

    pub fn byte_size(&self) -> usize {
        (self.fast_kv_k.len()
            + self.fast_kv_v.len()
            + self.slow_kv_k.len()
            + self.slow_kv_v.len()
            + self.fast_delta.len()
            + self.slow_delta.len())
            * core::mem::size_of::<f32>()
            + 2 * core::mem::size_of::<usize>()
    }
}

#[derive(Clone, Debug)]
pub struct ByteWingState {
    pub left_caches: Vec<RingKvCache>,
    pub right_caches: Vec<RingKvCache>,
    pub umes: UmesKvState,
    pub cutter: SubwordCutter,
    pub word_buf: Vec<f32>,
    pub word_buf_len: usize,
    pub prev_word_vec: Vec<f32>,
    pub active_byte_ctx: Vec<f32>,
    pub active_word_slots: Vec<f32>,
    pub word_byte_slot: usize,
    pub hist_bytes: [u16; 6],
    pub hist_len: usize,
    pub utf8_state: u8,
    pub left_pos: usize,
    pub right_pos: usize,
}

impl ByteWingState {
    pub fn new(spec: &Galois03aArchSpec, init_k: &[f32], init_v: &[f32]) -> Self {
        let d_byte = spec.d_byte as usize;
        let left_caches = (0..spec.n_byte_left)
            .map(|_| RingKvCache::new(BYTE_LEFT_WINDOW, d_byte))
            .collect();
        let right_caches = (0..spec.n_byte_right)
            .map(|_| RingKvCache::new(BYTE_RIGHT_WINDOW, d_byte))
            .collect();
        Self {
            left_caches,
            right_caches,
            umes: UmesKvState::new(init_k, init_v),
            cutter: SubwordCutter::new(),
            word_buf: vec![0.0; MAX_B_PER_WORD * d_byte],
            word_buf_len: 0,
            prev_word_vec: vec![0.0; d_byte],
            active_byte_ctx: vec![0.0; d_byte],
            active_word_slots: vec![0.0; MAX_B_PER_WORD * d_byte],
            word_byte_slot: 0,
            hist_bytes: [256; 6],
            hist_len: 0,
            utf8_state: 0,
            left_pos: 0,
            right_pos: 0,
        }
    }

    pub fn reset(&mut self, init_k: &[f32], init_v: &[f32]) {
        for c in &mut self.left_caches {
            c.reset();
        }
        for c in &mut self.right_caches {
            c.reset();
        }
        self.umes.reset(init_k, init_v);
        self.cutter.reset();
        self.word_buf.fill(0.0);
        self.word_buf_len = 0;
        self.prev_word_vec.fill(0.0);
        self.active_byte_ctx.fill(0.0);
        self.active_word_slots.fill(0.0);
        self.word_byte_slot = 0;
        self.hist_bytes = [256; 6];
        self.hist_len = 0;
        self.utf8_state = 0;
        self.left_pos = 0;
        self.right_pos = 0;
    }

    pub fn push_hist_byte(&mut self, b: u16) {
        self.hist_bytes[5] = self.hist_bytes[4];
        self.hist_bytes[4] = self.hist_bytes[3];
        self.hist_bytes[3] = self.hist_bytes[2];
        self.hist_bytes[2] = self.hist_bytes[1];
        self.hist_bytes[1] = self.hist_bytes[0];
        self.hist_bytes[0] = b;
        if self.hist_len < 6 {
            self.hist_len += 1;
        }
    }

    pub fn byte_size(&self) -> usize {
        let left: usize = self.left_caches.iter().map(RingKvCache::byte_size).sum();
        let right: usize = self.right_caches.iter().map(RingKvCache::byte_size).sum();
        let vecs = (self.word_buf.len()
            + self.prev_word_vec.len()
            + self.active_byte_ctx.len()
            + self.active_word_slots.len())
            * core::mem::size_of::<f32>();
        let scalars = core::mem::size_of::<[u16; 6]>()
            + 5 * core::mem::size_of::<usize>()
            + core::mem::size_of::<u8>()
            + core::mem::size_of::<SubwordCutter>();
        left + right + self.umes.byte_size() + vecs + scalars
    }
}

#[derive(Clone, Debug)]
pub struct WordTrunkState {
    pub prelude_caches: Vec<RingKvCache>,
    pub core_caches: Vec<RingKvCache>,
    pub coda_caches: Vec<RingKvCache>,
    pub mem_bank: TrunkMemoryBank,
    pub z_prev: Vec<f32>,
    pub word_pos: usize,
}

impl WordTrunkState {
    pub fn new(spec: &Galois03aArchSpec, z_bos_raw: &[f32]) -> Self {
        let swa = spec.swa_trunk as usize;
        let d_trunk = spec.d_trunk as usize;
        let prelude_caches = (0..spec.n_prelude)
            .map(|_| RingKvCache::new(swa, d_trunk))
            .collect();
        let core_caches = (0..spec.n_core)
            .map(|_| RingKvCache::new(swa, d_trunk))
            .collect();
        let coda_caches = (0..spec.n_coda)
            .map(|_| RingKvCache::new(swa, d_trunk))
            .collect();
        let mut z_prev = vec![0.0; d_trunk];
        let n = z_bos_raw.len().min(d_trunk);
        z_prev[..n].copy_from_slice(&z_bos_raw[..n]);
        Self {
            prelude_caches,
            core_caches,
            coda_caches,
            mem_bank: TrunkMemoryBank::new(spec.h_mem as usize),
            z_prev,
            word_pos: 0,
        }
    }

    pub fn reset(&mut self, z_bos_raw: &[f32]) {
        for c in &mut self.prelude_caches {
            c.reset();
        }
        for c in &mut self.core_caches {
            c.reset();
        }
        for c in &mut self.coda_caches {
            c.reset();
        }
        self.mem_bank.reset();
        self.z_prev.fill(0.0);
        let n = z_bos_raw.len().min(self.z_prev.len());
        self.z_prev[..n].copy_from_slice(&z_bos_raw[..n]);
        self.word_pos = 0;
    }

    pub fn byte_size(&self) -> usize {
        let pre: usize = self.prelude_caches.iter().map(RingKvCache::byte_size).sum();
        let core: usize = self.core_caches.iter().map(RingKvCache::byte_size).sum();
        let coda: usize = self.coda_caches.iter().map(RingKvCache::byte_size).sum();
        pre + core
            + coda
            + self.mem_bank.byte_size()
            + self.z_prev.len() * core::mem::size_of::<f32>()
            + core::mem::size_of::<usize>()
    }
}

#[derive(Clone, Debug)]
pub struct SessionSnapshot {
    pub byte_wing: ByteWingState,
    pub word_trunk: WordTrunkState,
    pub zbt: crate::zbt::ZbtState,
    pub committed_clauses: u64,
    pub zbt_updates: u64,
}
