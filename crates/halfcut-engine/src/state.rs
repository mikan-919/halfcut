//! Fixed-capacity O(1) streaming session state and snapshot types for `HalfcutEngine`,
//! aligned 1-to-1 with `Galois-03a` CUDA (`StreamCutterState`, delayed `m' <= M - 2`
//! 128-slot `U-MES-KV`, `Spin-VO-RoPE` rotor scan, and 2D `(word, loop*block)` 4-expert bank).

use halfcut_dfa::{MAX_B_PER_CHAR, MAX_B_PER_WORD, MAX_C_PER_WORD, UTF8_DFA, fnv1a_bytes};
use halfcut_format::Galois03aArchSpec;
use halfcut_tensor::quat_exp_su2_f32;

pub const BYTE_LEFT_WINDOW: usize = 4;
pub const BYTE_RIGHT_WINDOW: usize = 6;
pub const UMES_HEADS: usize = 4;
pub const UMES_SLOTS: usize = 32;
pub const UMES_HD: usize = 16;
pub const UMES_TOTAL_DIM: usize = UMES_HEADS * UMES_HD;
pub const UMES_BANK_LEN: usize = UMES_HEADS * UMES_SLOTS * UMES_HD;
pub const UMES_MACRO_Q_CAP: usize = 4;

pub const NUM_MEM_EXPERTS: usize = 4;
pub const MEM_HEAD_DIM: usize = 16;
pub const MEM_MAT_ELEMS: usize = MEM_HEAD_DIM * MEM_HEAD_DIM; // 256
pub const MAX_LOOP_EMBS: usize = 6;

const INITIAL_HIST_BYTES: [u16; 6] = [256, 257, 258, 259, 260, 261];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum G02CharClass {
    Whitespace,
    AsciiIdent,
    AsciiPunct,
    ClauseAnchor,
    CjkKana,
    CjkOther,
}

#[inline]
fn classify_g02_char(ch: &[u8]) -> G02CharClass {
    if ch.is_empty() {
        return G02CharClass::Whitespace;
    }
    let b0 = ch[0];
    if ch.len() == 1 {
        if matches!(b0, b'\n' | b'.' | b';' | b'{' | b'}') {
            G02CharClass::ClauseAnchor
        } else if b0 <= 0x20 {
            G02CharClass::Whitespace
        } else if b0.is_ascii_alphanumeric() || b0 == b'_' {
            G02CharClass::AsciiIdent
        } else {
            G02CharClass::AsciiPunct
        }
    } else if ch.len() == 3 && b0 == 0xE3 && ch[1] == 0x80 && matches!(ch[2], 0x81 | 0x82) {
        if ch[2] == 0x82 {
            G02CharClass::ClauseAnchor
        } else {
            G02CharClass::AsciiPunct
        }
    } else if ch.len() == 3 && b0 == 0xEF && ch[1] == 0xBC && matches!(ch[2], 0x81 | 0x9F) {
        G02CharClass::ClauseAnchor
    } else if ch.len() == 3 && b0 == 0xE3 && (0x81..=0x83).contains(&ch[1]) {
        G02CharClass::CjkKana
    } else {
        G02CharClass::CjkOther
    }
}

#[inline]
fn is_g02_tier2_word_cut(
    prev_char_hash: u32,
    cur_char: &[u8],
    cur_word_chars: usize,
    cur_word_byte_len: usize,
) -> bool {
    if cur_word_chars >= MAX_C_PER_WORD || cur_word_byte_len >= 6 {
        return true;
    }
    match classify_g02_char(cur_char) {
        G02CharClass::Whitespace | G02CharClass::ClauseAnchor | G02CharClass::AsciiPunct => true,
        G02CharClass::CjkKana | G02CharClass::CjkOther => {
            let h = fnv1a_bytes(prev_char_hash ^ 0x9E37_79B9, cur_char);
            (h & 0x1) == 0
        }
        G02CharClass::AsciiIdent => {
            if cur_word_chars >= 3 {
                let h = fnv1a_bytes(prev_char_hash ^ 0x811C_9DC5, cur_char);
                (h & 0x3) == 0
            } else {
                false
            }
        }
    }
}

#[inline]
fn word_ends_with_clause_anchor(word: &[u8]) -> bool {
    let n = word.len();
    if n == 0 {
        return false;
    }
    let last = word[n - 1];
    if matches!(last, b'\n' | b'.' | b';' | b'{' | b'}') {
        return true;
    }
    if n >= 3 {
        let tail = &word[n - 3..n];
        if tail == [0xE3, 0x80, 0x82] || tail == [0xEF, 0xBC, 0x81] || tail == [0xEF, 0xBC, 0x9F] {
            return true;
        }
    }
    false
}

#[inline]
fn is_g02_tier3_macro_cut(
    prev_word_hash: u32,
    cur_word: &[u8],
    cur_macro_words: usize,
    cur_macro_byte_len: usize,
) -> bool {
    if cur_macro_words >= 2 || cur_macro_byte_len >= 8 {
        return true;
    }
    if word_ends_with_clause_anchor(cur_word) {
        return true;
    }
    if cur_macro_words >= 1 && cur_macro_byte_len >= 5 {
        let h = fnv1a_bytes(prev_word_hash ^ 0xA5A5_5A5A, cur_word);
        return (h & 0x1) == 0;
    }
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct G02StepBoundary {
    pub dfa_before: u8,
    pub char_completed: bool,
    pub word_completed: bool,
    pub macro_completed: bool,
}

/// Zero-heap fixed-capacity port of `galois_02::cutter::StreamCutterState`.
#[derive(Clone, Copy, Debug)]
pub struct G02StreamCutter {
    pub dfa_state: u8,
    cur_char_bytes: [u8; MAX_B_PER_CHAR],
    cur_char_len: usize,
    cur_word_bytes: [u8; 16],
    cur_word_len: usize,
    cur_word_chars: usize,
    cur_macro_words: usize,
    cur_macro_bytes: usize,
    prev_char_hash: u32,
    prev_word_hash: u32,
}

impl Default for G02StreamCutter {
    fn default() -> Self {
        Self::new()
    }
}

impl G02StreamCutter {
    pub fn new() -> Self {
        Self {
            dfa_state: 0,
            cur_char_bytes: [0; MAX_B_PER_CHAR],
            cur_char_len: 0,
            cur_word_bytes: [0; 16],
            cur_word_len: 0,
            cur_word_chars: 0,
            cur_macro_words: 0,
            cur_macro_bytes: 0,
            prev_char_hash: 0x811C_9DC5,
            prev_word_hash: 0x811C_9DC5,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn push_byte(&mut self, byte: u8) -> G02StepBoundary {
        let dfa_before = self.dfa_state;
        if self.cur_char_len < MAX_B_PER_CHAR {
            self.cur_char_bytes[self.cur_char_len] = byte;
            self.cur_char_len += 1;
        }
        let next_dfa = UTF8_DFA.step(dfa_before, byte);
        self.dfa_state = next_dfa;

        let char_completed = next_dfa == 0 || self.cur_char_len >= MAX_B_PER_CHAR;
        if !char_completed {
            return G02StepBoundary {
                dfa_before,
                char_completed: false,
                word_completed: false,
                macro_completed: false,
            };
        }

        self.dfa_state = 0;
        self.cur_word_chars += 1;
        let ch_len = self.cur_char_len;
        let avail = 16usize.saturating_sub(self.cur_word_len);
        let copy_n = ch_len.min(avail);
        self.cur_word_bytes[self.cur_word_len..self.cur_word_len + copy_n]
            .copy_from_slice(&self.cur_char_bytes[..copy_n]);
        self.cur_word_len += copy_n;

        let ch_slice = &self.cur_char_bytes[..ch_len];
        let cur_ch_hash = fnv1a_bytes(0x811C_9DC5, ch_slice);
        let word_completed = is_g02_tier2_word_cut(
            self.prev_char_hash,
            ch_slice,
            self.cur_word_chars,
            self.cur_word_len,
        );
        self.prev_char_hash = cur_ch_hash;
        self.cur_char_len = 0;

        if !word_completed {
            return G02StepBoundary {
                dfa_before,
                char_completed: true,
                word_completed: false,
                macro_completed: false,
            };
        }

        let w_slice = &self.cur_word_bytes[..self.cur_word_len];
        self.cur_macro_words += 1;
        self.cur_macro_bytes += w_slice.len();
        let cur_w_hash = fnv1a_bytes(0x811C_9DC5, w_slice);
        let macro_completed = is_g02_tier3_macro_cut(
            self.prev_word_hash,
            w_slice,
            self.cur_macro_words,
            self.cur_macro_bytes,
        );
        self.prev_word_hash = cur_w_hash;
        self.cur_word_len = 0;
        self.cur_word_chars = 0;

        if macro_completed {
            self.cur_macro_words = 0;
            self.cur_macro_bytes = 0;
        }

        G02StepBoundary {
            dfa_before,
            char_completed: true,
            word_completed: true,
            macro_completed,
        }
    }
}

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

#[derive(Clone, Copy, Debug)]
pub struct UmesWordWrite {
    pub kw: [f32; UMES_TOTAL_DIM],
    pub vw: [f32; UMES_TOTAL_DIM],
    pub beta_raw: [f32; UMES_HEADS],
}

impl Default for UmesWordWrite {
    fn default() -> Self {
        Self {
            kw: [0.0; UMES_TOTAL_DIM],
            vw: [0.0; UMES_TOTAL_DIM],
            beta_raw: [0.0; UMES_HEADS],
        }
    }
}

/// Delayed `m' <= M - 2` 128-slot `U-MES-KV` state with fixed 2-macro staging ring.
#[derive(Clone, Debug)]
pub struct UmesKvState {
    pub k: Vec<f32>,
    pub v: Vec<f32>,
    pub cur_macro: [UmesWordWrite; UMES_MACRO_Q_CAP],
    pub cur_macro_len: usize,
    pub prev_macro: [UmesWordWrite; UMES_MACRO_Q_CAP],
    pub prev_macro_len: usize,
    pub has_prev_macro: bool,
}

impl UmesKvState {
    pub fn new(init_k: &[f32], init_v: &[f32]) -> Self {
        let mut s = Self {
            k: vec![0.0; UMES_BANK_LEN],
            v: vec![0.0; UMES_BANK_LEN],
            cur_macro: [UmesWordWrite::default(); UMES_MACRO_Q_CAP],
            cur_macro_len: 0,
            prev_macro: [UmesWordWrite::default(); UMES_MACRO_Q_CAP],
            prev_macro_len: 0,
            has_prev_macro: false,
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
        self.cur_macro_len = 0;
        self.prev_macro_len = 0;
        self.has_prev_macro = false;
    }

    pub fn byte_size(&self) -> usize {
        (self.k.len() + self.v.len()) * core::mem::size_of::<f32>()
            + 2 * core::mem::size_of::<[UmesWordWrite; UMES_MACRO_Q_CAP]>()
            + 2 * core::mem::size_of::<usize>()
            + core::mem::size_of::<bool>()
    }
}

/// Stateful `Spin-VO-RoPE` (`transport_v = 3, use_base_clock = 1, na_scale = 0.25`) rotor chain.
#[derive(Clone, Debug)]
pub struct SpinRotorChain {
    pub num_heads: usize,
    pub head_dim: usize,
    pub rope_base: f32,
    pub q_l: Vec<[f32; 4]>,
    pub q_r: Vec<[f32; 4]>,
    pub p_l: Vec<[f32; 4]>,
    pub p_r: Vec<[f32; 4]>,
}

impl SpinRotorChain {
    pub fn new(num_heads: usize, head_dim: usize, rope_base: f32) -> Self {
        let b4 = (head_dim / 4).max(1);
        let total = num_heads.max(1) * b4;
        let mut s = Self {
            num_heads: num_heads.max(1),
            head_dim: b4 * 4,
            rope_base,
            q_l: vec![[1.0, 0.0, 0.0, 0.0]; total],
            q_r: vec![[1.0, 0.0, 0.0, 0.0]; total],
            p_l: vec![[1.0, 0.0, 0.0, 0.0]; total],
            p_r: vec![[1.0, 0.0, 0.0, 0.0]; total],
        };
        s.reset();
        s
    }

    pub fn reset(&mut self) {
        let b4 = (self.head_dim / 4).max(1);
        let hd_f = self.head_dim as f32;
        for h in 0..self.num_heads {
            for blk in 0..b4 {
                let idx = h * b4 + blk;
                let pair0 = (2 * blk) as f32;
                let pair1 = pair0 + 1.0;
                let theta0 = self.rope_base.powf(-2.0 * pair0 / hd_f);
                let theta1 = self.rope_base.powf(-2.0 * pair1 / hd_f);
                let w_lx0 = 0.5 * (theta1 + theta0);
                let w_rx0 = 0.5 * (theta1 - theta0);
                self.q_l[idx] = quat_exp_su2_f32(-w_lx0, 0.0, 0.0);
                self.q_r[idx] = quat_exp_su2_f32(-w_rx0, 0.0, 0.0);
                self.p_l[idx] = [1.0, 0.0, 0.0, 0.0];
                self.p_r[idx] = [1.0, 0.0, 0.0, 0.0];
            }
        }
    }

    pub fn byte_size(&self) -> usize {
        (self.q_l.len() + self.q_r.len() + self.p_l.len() + self.p_r.len())
            * core::mem::size_of::<[f32; 4]>()
            + 2 * core::mem::size_of::<usize>()
            + core::mem::size_of::<f32>()
    }
}

/// Per-`(loop r, block ell)` state on the 2D `(word, depth)` causal lattice.
#[derive(Clone, Debug)]
pub struct CoreLatticeStepState {
    pub cache: RingKvCache,
    pub rotors: SpinRotorChain,
    /// `[h_mem * 4 * 256]` 4-expert `16x16` matrix bank from the previous word at this `(r, ell)`.
    pub bank: Vec<f32>,
}

impl CoreLatticeStepState {
    pub fn new(swa: usize, d_trunk: usize, h_trunk: usize, h_mem: usize, rope_base: f32) -> Self {
        let hm = h_mem.max(1);
        let hd = (d_trunk / h_trunk.max(1)).max(4);
        Self {
            cache: RingKvCache::new(swa, d_trunk),
            rotors: SpinRotorChain::new(h_trunk.max(1), hd, rope_base),
            bank: vec![0.0; hm * NUM_MEM_EXPERTS * MEM_MAT_ELEMS],
        }
    }

    pub fn reset(&mut self) {
        self.cache.reset();
        self.rotors.reset();
        self.bank.fill(0.0);
    }

    pub fn byte_size(&self) -> usize {
        self.cache.byte_size()
            + self.rotors.byte_size()
            + self.bank.len() * core::mem::size_of::<f32>()
    }
}

/// Fixed-capacity cached GOPA multi-mode plan for the active open word.
#[derive(Clone, Debug)]
pub struct TrunkWordPlan {
    pub h_norm: Vec<f32>,
    pub h_plan: Vec<f32>,
    pub modes: Vec<Vec<f32>>,
    pub mode_probs: Vec<f32>,
    pub k_star: usize,
    pub loops_used: usize,
}

impl TrunkWordPlan {
    pub fn new(spec: &Galois03aArchSpec) -> Self {
        let d = spec.d_trunk as usize;
        let k = (spec.k_hyp as usize).max(1);
        Self {
            h_norm: vec![0.0; d],
            h_plan: vec![0.0; d],
            modes: (0..k).map(|_| vec![0.0; d]).collect(),
            mode_probs: vec![1.0 / (k as f32); k],
            k_star: 0,
            loops_used: (spec.default_loops as usize).clamp(1, MAX_LOOP_EMBS),
        }
    }

    pub fn byte_size(&self) -> usize {
        let modes_f: usize = self.modes.iter().map(Vec::len).sum();
        (self.h_norm.len() + self.h_plan.len() + modes_f + self.mode_probs.len())
            * core::mem::size_of::<f32>()
            + 2 * core::mem::size_of::<usize>()
    }
}

#[derive(Clone, Debug)]
pub struct ByteWingState {
    pub left_caches: Vec<RingKvCache>,
    pub right_caches: Vec<RingKvCache>,
    pub umes: UmesKvState,
    pub cutter: G02StreamCutter,
    pub word_pack_buf: Vec<f32>,
    pub word_byte_slot: usize,
    pub last_x_byte_left: Vec<f32>,
    pub prev_w_left: Vec<f32>,
    pub active_u_word_ctx: Vec<f32>,
    pub active_word_slots: Vec<f32>,
    pub active_plan: TrunkWordPlan,
    pub hist_bytes: [u16; 6],
    pub utf8_state: u8,
    pub byte_pos: usize,
}

impl ByteWingState {
    pub fn new(
        spec: &Galois03aArchSpec,
        init_k: &[f32],
        init_v: &[f32],
        byte_bos: &[f32],
        w_bos: &[f32],
    ) -> Self {
        let d_byte = spec.d_byte as usize;
        let left_caches = (0..spec.n_byte_left)
            .map(|_| RingKvCache::new(BYTE_LEFT_WINDOW, d_byte))
            .collect();
        let right_caches = (0..spec.n_byte_right)
            .map(|_| RingKvCache::new(BYTE_RIGHT_WINDOW, d_byte))
            .collect();
        let mut last_x_byte_left = vec![0.0; d_byte];
        let nb = byte_bos.len().min(d_byte);
        last_x_byte_left[..nb].copy_from_slice(&byte_bos[..nb]);
        let mut prev_w_left = vec![0.0; d_byte];
        let nw = w_bos.len().min(d_byte);
        prev_w_left[..nw].copy_from_slice(&w_bos[..nw]);

        Self {
            left_caches,
            right_caches,
            umes: UmesKvState::new(init_k, init_v),
            cutter: G02StreamCutter::new(),
            word_pack_buf: vec![0.0; MAX_B_PER_WORD * d_byte],
            word_byte_slot: 0,
            last_x_byte_left,
            prev_w_left,
            active_u_word_ctx: vec![0.0; d_byte],
            active_word_slots: vec![0.0; MAX_B_PER_WORD * d_byte],
            active_plan: TrunkWordPlan::new(spec),
            hist_bytes: INITIAL_HIST_BYTES,
            utf8_state: 0,
            byte_pos: 0,
        }
    }

    pub fn reset(
        &mut self,
        init_k: &[f32],
        init_v: &[f32],
        byte_bos: &[f32],
        w_bos: &[f32],
    ) {
        for c in &mut self.left_caches {
            c.reset();
        }
        for c in &mut self.right_caches {
            c.reset();
        }
        self.umes.reset(init_k, init_v);
        self.cutter.reset();
        self.word_pack_buf.fill(0.0);
        self.word_byte_slot = 0;
        self.last_x_byte_left.fill(0.0);
        let nb = byte_bos.len().min(self.last_x_byte_left.len());
        self.last_x_byte_left[..nb].copy_from_slice(&byte_bos[..nb]);
        self.prev_w_left.fill(0.0);
        let nw = w_bos.len().min(self.prev_w_left.len());
        self.prev_w_left[..nw].copy_from_slice(&w_bos[..nw]);
        self.active_u_word_ctx.fill(0.0);
        self.active_word_slots.fill(0.0);
        self.hist_bytes = INITIAL_HIST_BYTES;
        self.utf8_state = 0;
        self.byte_pos = 0;
    }

    pub fn push_hist_byte(&mut self, b: u16) {
        self.hist_bytes[5] = self.hist_bytes[4];
        self.hist_bytes[4] = self.hist_bytes[3];
        self.hist_bytes[3] = self.hist_bytes[2];
        self.hist_bytes[2] = self.hist_bytes[1];
        self.hist_bytes[1] = self.hist_bytes[0];
        self.hist_bytes[0] = b;
    }

    pub fn byte_size(&self) -> usize {
        let left: usize = self.left_caches.iter().map(RingKvCache::byte_size).sum();
        let right: usize = self.right_caches.iter().map(RingKvCache::byte_size).sum();
        let vecs = (self.word_pack_buf.len()
            + self.last_x_byte_left.len()
            + self.prev_w_left.len()
            + self.active_u_word_ctx.len()
            + self.active_word_slots.len())
            * core::mem::size_of::<f32>();
        let scalars = core::mem::size_of::<[u16; 6]>()
            + 2 * core::mem::size_of::<usize>()
            + core::mem::size_of::<u8>()
            + core::mem::size_of::<G02StreamCutter>();
        left + right + self.umes.byte_size() + self.active_plan.byte_size() + vecs + scalars
    }
}

#[derive(Clone, Debug)]
pub struct WordTrunkState {
    pub prelude_caches: Vec<RingKvCache>,
    pub prelude_rotors: Vec<SpinRotorChain>,
    pub core_steps: Vec<CoreLatticeStepState>,
    pub coda_caches: Vec<RingKvCache>,
    pub coda_rotors: Vec<SpinRotorChain>,
    pub word_pos: usize,
}

impl WordTrunkState {
    pub fn new(spec: &Galois03aArchSpec) -> Self {
        let swa = spec.swa_trunk as usize;
        let d_trunk = spec.d_trunk as usize;
        let h_trunk = (spec.h_trunk as usize).max(1);
        let hd = (d_trunk / h_trunk).max(4);
        let h_mem = (spec.h_mem as usize).max(1);
        let r_loops = (spec.default_loops as usize).clamp(1, MAX_LOOP_EMBS);
        let n_core = spec.n_core as usize;
        let rb = spec.rope_base;

        let prelude_caches = (0..spec.n_prelude)
            .map(|_| RingKvCache::new(swa, d_trunk))
            .collect();
        let prelude_rotors = (0..spec.n_prelude)
            .map(|_| SpinRotorChain::new(h_trunk, hd, rb))
            .collect();
        let core_steps = (0..r_loops * n_core)
            .map(|_| CoreLatticeStepState::new(swa, d_trunk, h_trunk, h_mem, rb))
            .collect();
        let coda_caches = (0..spec.n_coda)
            .map(|_| RingKvCache::new(swa, d_trunk))
            .collect();
        let coda_rotors = (0..spec.n_coda)
            .map(|_| SpinRotorChain::new(h_trunk, hd, rb))
            .collect();

        Self {
            prelude_caches,
            prelude_rotors,
            core_steps,
            coda_caches,
            coda_rotors,
            word_pos: 0,
        }
    }

    pub fn reset(&mut self) {
        for c in &mut self.prelude_caches {
            c.reset();
        }
        for r in &mut self.prelude_rotors {
            r.reset();
        }
        for s in &mut self.core_steps {
            s.reset();
        }
        for c in &mut self.coda_caches {
            c.reset();
        }
        for r in &mut self.coda_rotors {
            r.reset();
        }
        self.word_pos = 0;
    }

    pub fn byte_size(&self) -> usize {
        let pre_c: usize = self.prelude_caches.iter().map(RingKvCache::byte_size).sum();
        let pre_r: usize = self
            .prelude_rotors
            .iter()
            .map(SpinRotorChain::byte_size)
            .sum();
        let core: usize = self
            .core_steps
            .iter()
            .map(CoreLatticeStepState::byte_size)
            .sum();
        let coda_c: usize = self.coda_caches.iter().map(RingKvCache::byte_size).sum();
        let coda_r: usize = self.coda_rotors.iter().map(SpinRotorChain::byte_size).sum();
        pre_c + pre_r + core + coda_c + coda_r + core::mem::size_of::<usize>()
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
