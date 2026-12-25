//! `ZBT`: Zero-Backprop Plasticity via low-rank Clock-1 adapters (`Delta W_ctx`, `Delta W_nibble`)
//! with active-support row masking, `ns5_lowrank_ortho` orthogonalization, optional protected-basis
//! nullspace projection (`zbt.prot_d3`, `zbt.prot_d2`), and an O(1) fixed-capacity Clock-1 episodic
//! copy ring (`r_fast` slots, zero dynamic growth).

use halfcut_format::{Galois03aArchSpec, HcptBundle, TensorRecord, ZbtSessionDelta};
use halfcut_tensor::{dot_f32, ns5_lowrank_ortho};

use crate::helpers::{load_vec_opt, sigmoid};

pub const NIBBLE_ROWS: usize = 16 + 256;
pub const EPISODIC_KEY_CAP: usize = 64;
pub const EPISODIC_VAL_CAP: usize = 128;
pub const MIN_EPISODIC_SLOTS: usize = 256;
pub const MAX_SUPPRESSED: usize = 256;
const EPISODIC_ROW_FLOATS: usize = 3 + EPISODIC_KEY_CAP + EPISODIC_VAL_CAP;

#[derive(Clone, Copy, Debug)]
pub struct EpisodicSlot {
    pub key_len: u8,
    pub val_len: u8,
    pub hits: u32,
    pub key: [u8; EPISODIC_KEY_CAP],
    pub val: [u8; EPISODIC_VAL_CAP],
}

impl Default for EpisodicSlot {
    fn default() -> Self {
        Self {
            key_len: 0,
            val_len: 0,
            hits: 0,
            key: [0u8; EPISODIC_KEY_CAP],
            val: [0u8; EPISODIC_VAL_CAP],
        }
    }
}

#[derive(Clone, Debug)]
pub struct ZbtState {
    pub preset: String,
    pub d_trunk: usize,
    pub d_byte: usize,
    pub r_fast: usize,
    pub commit_count: u64,

    pub ctx_a: Vec<f32>,
    pub ctx_b: Vec<f32>,

    pub nibble_a: Vec<f32>,
    pub nibble_b: Vec<f32>,

    pub episodic_ring: Vec<EpisodicSlot>,
    pub episodic_cursor: usize,

    pub suppressed: Vec<(Vec<u8>, String)>,
    suppressed_cursor: usize,

    pub prot_d3: Option<Vec<f32>>,
    pub prot_d3_rank: usize,
    pub prot_d2: Option<Vec<f32>>,
    pub prot_d2_rank: usize,
}

impl ZbtState {
    pub fn new(spec: &Galois03aArchSpec) -> Self {
        let r = (spec.r_fast as usize).max(1);
        let ep_cap = r.max(MIN_EPISODIC_SLOTS);
        let d_trunk = spec.d_trunk as usize;
        let d_byte = spec.d_byte as usize;
        Self {
            preset: spec.preset.clone(),
            d_trunk,
            d_byte,
            r_fast: r,
            commit_count: 0,
            ctx_a: vec![0.0; d_byte * r],
            ctx_b: vec![0.0; r * d_trunk],
            nibble_a: vec![0.0; NIBBLE_ROWS * r],
            nibble_b: vec![0.0; r * d_byte],
            episodic_ring: vec![EpisodicSlot::default(); ep_cap],
            episodic_cursor: 0,
            suppressed: Vec::new(),
            suppressed_cursor: 0,
            prot_d3: None,
            prot_d3_rank: 0,
            prot_d2: None,
            prot_d2_rank: 0,
        }
    }

    pub fn byte_size(&self) -> usize {
        (self.ctx_a.len() + self.ctx_b.len() + self.nibble_a.len() + self.nibble_b.len())
            * core::mem::size_of::<f32>()
            + self.episodic_ring.len() * core::mem::size_of::<EpisodicSlot>()
            + self.suppressed.len() * core::mem::size_of::<(Vec<u8>, String)>()
            + core::mem::size_of::<usize>()
            + core::mem::size_of::<u64>()
    }

    pub fn clear_all(&mut self) {
        self.ctx_a.fill(0.0);
        self.ctx_b.fill(0.0);
        self.nibble_a.fill(0.0);
        self.nibble_b.fill(0.0);
        self.episodic_ring.fill(EpisodicSlot::default());
        self.episodic_cursor = 0;
        self.suppressed.clear();
        self.suppressed_cursor = 0;
        self.commit_count = 0;
    }

    pub fn from_hcpt(bundle: &HcptBundle) -> Result<Self, String> {
        let mut z = Self::new(&bundle.spec);
        if let Some(p3) = load_vec_opt(bundle, "zbt.prot_d3")?
            && z.d_trunk > 0
            && p3.len().is_multiple_of(z.d_trunk)
        {
            z.prot_d3_rank = p3.len() / z.d_trunk;
            z.prot_d3 = Some(p3);
        }
        if let Some(p2) = load_vec_opt(bundle, "zbt.prot_d2")?
            && z.d_byte > 0
            && p2.len().is_multiple_of(z.d_byte)
        {
            z.prot_d2_rank = p2.len() / z.d_byte;
            z.prot_d2 = Some(p2);
        }
        Ok(z)
    }

    pub fn save_hcpt(&self, tensors: &mut Vec<TensorRecord>) {
        if let Some(ref p3) = self.prot_d3 {
            tensors.push(TensorRecord::from_f32(
                "zbt.prot_d3",
                vec![self.prot_d3_rank, self.d_trunk],
                p3,
            ));
        }
        if let Some(ref p2) = self.prot_d2 {
            tensors.push(TensorRecord::from_f32(
                "zbt.prot_d2",
                vec![self.prot_d2_rank, self.d_byte],
                p2,
            ));
        }
    }

    pub fn apply_ctx_delta(&self, z_trunk: &[f32], out_ctx: &mut [f32]) {
        let r = self.r_fast;
        let mut mid = vec![0.0; r];
        for (ri, m) in mid.iter_mut().enumerate() {
            let b_row = &self.ctx_b[ri * self.d_trunk..(ri + 1) * self.d_trunk];
            *m = dot_f32(b_row, z_trunk);
        }
        for (row, o) in out_ctx.iter_mut().enumerate() {
            let a_row = &self.ctx_a[row * r..(row + 1) * r];
            *o += dot_f32(a_row, &mid);
        }
    }

    pub fn apply_nibble_delta(
        &self,
        h_byte: &[f32],
        hi_logits: &mut [f32; 16],
        lo_logits: &mut [f32; 256],
    ) {
        let r = self.r_fast;
        let mut mid = vec![0.0; r];
        for (ri, m) in mid.iter_mut().enumerate() {
            let b_row = &self.nibble_b[ri * self.d_byte..(ri + 1) * self.d_byte];
            *m = dot_f32(b_row, h_byte);
        }
        for (row, hi) in hi_logits.iter_mut().enumerate() {
            let a_row = &self.nibble_a[row * r..(row + 1) * r];
            *hi += dot_f32(a_row, &mid);
        }
        for (b, lo) in lo_logits.iter_mut().enumerate() {
            let a_row = &self.nibble_a[(16 + b) * r..(16 + b + 1) * r];
            *lo += dot_f32(a_row, &mid);
        }
    }

    fn project_nullspace(mat: &mut [f32], rows: usize, dim: usize, prot: &[f32], rank: usize) {
        for r in 0..rows {
            let row = &mut mat[r * dim..(r + 1) * dim];
            for p in 0..rank {
                let p_vec = &prot[p * dim..(p + 1) * dim];
                let p_norm_sq = dot_f32(p_vec, p_vec);
                if p_norm_sq > 1e-12 {
                    let coeff = dot_f32(row, p_vec) / p_norm_sq;
                    for i in 0..dim {
                        row[i] -= coeff * p_vec[i];
                    }
                }
            }
        }
    }

    fn ortho_lowrank_preserve_scale(
        a: &mut [f32],
        b_rowmajor: &mut [f32],
        rows: usize,
        cols: usize,
        rank: usize,
    ) {
        let orig_a = (dot_f32(a, a)).sqrt();
        let orig_b = (dot_f32(b_rowmajor, b_rowmajor)).sqrt();
        if orig_a < 1e-8 || orig_b < 1e-8 {
            return;
        }
        let mut b_col = vec![0.0f32; cols * rank];
        for ri in 0..rank {
            for ci in 0..cols {
                b_col[ci * rank + ri] = b_rowmajor[ri * cols + ci];
            }
        }
        ns5_lowrank_ortho(a, &mut b_col, rows, cols, rank, 5);
        for ri in 0..rank {
            for ci in 0..cols {
                b_rowmajor[ri * cols + ci] = b_col[ci * rank + ri];
            }
        }
        let new_a = (dot_f32(a, a) + 1e-12).sqrt();
        let new_b = (dot_f32(b_rowmajor, b_rowmajor) + 1e-12).sqrt();
        let sa = (orig_a / new_a).min(4.0);
        let sb = (orig_b / new_b).min(4.0);
        for v in a.iter_mut() {
            *v *= sa;
        }
        for v in b_rowmajor.iter_mut() {
            *v *= sb;
        }
    }

    pub fn is_suppressed(&self, raw_keys: &[u8], surface: &str) -> bool {
        self.suppressed.iter().any(|(k, v)| {
            let key_match = k.is_empty() || k.as_slice() == raw_keys;
            let val_match = v.is_empty() || v == surface;
            key_match && val_match
        })
    }

    fn push_suppressed(&mut self, raw_keys: &[u8], surface: &str) {
        if raw_keys.is_empty() && surface.is_empty() {
            return;
        }
        if self
            .suppressed
            .iter()
            .any(|(k, v)| k.as_slice() == raw_keys && v == surface)
        {
            return;
        }
        let entry = (raw_keys.to_vec(), surface.to_string());
        if self.suppressed.len() < MAX_SUPPRESSED {
            self.suppressed.push(entry);
        } else {
            let idx = self.suppressed_cursor % MAX_SUPPRESSED;
            self.suppressed[idx] = entry;
            self.suppressed_cursor = (idx + 1) % MAX_SUPPRESSED;
        }
    }

    pub fn forget_entry(&mut self, raw_keys: &[u8], surface: &str) -> bool {
        if raw_keys.is_empty() && surface.is_empty() {
            return false;
        }
        let mut removed = false;
        for slot in &mut self.episodic_ring {
            if slot.hits == 0 {
                continue;
            }
            let slot_key = &slot.key[..slot.key_len as usize];
            let Ok(slot_val) = core::str::from_utf8(&slot.val[..slot.val_len as usize]) else {
                continue;
            };
            let key_matches = raw_keys.is_empty() || slot_key == raw_keys;
            let val_matches = surface.is_empty() || slot_val == surface;
            if key_matches && val_matches {
                *slot = EpisodicSlot::default();
                removed = true;
            }
        }
        self.push_suppressed(raw_keys, surface);
        removed
    }

    pub fn record_episodic(&mut self, raw_keys: &[u8], chosen_utf8: &str) {
        let chosen_bytes = chosen_utf8.as_bytes();
        let cap = self.episodic_ring.len();
        if cap == 0
            || raw_keys.is_empty()
            || chosen_bytes.is_empty()
            || raw_keys.len() > EPISODIC_KEY_CAP
            || chosen_bytes.len() > EPISODIC_VAL_CAP
            || self.is_suppressed(raw_keys, chosen_utf8)
        {
            return;
        }

        for slot in &mut self.episodic_ring {
            if slot.key_len as usize == raw_keys.len()
                && &slot.key[..raw_keys.len()] == raw_keys
                && slot.val_len as usize == chosen_bytes.len()
                && &slot.val[..chosen_bytes.len()] == chosen_bytes
            {
                slot.hits = slot.hits.saturating_add(1);
                return;
            }
        }

        let idx = self.episodic_cursor % cap;
        let mut entry = EpisodicSlot {
            key_len: raw_keys.len() as u8,
            val_len: chosen_bytes.len() as u8,
            hits: 1,
            key: [0u8; EPISODIC_KEY_CAP],
            val: [0u8; EPISODIC_VAL_CAP],
        };
        entry.key[..raw_keys.len()].copy_from_slice(raw_keys);
        entry.val[..chosen_bytes.len()].copy_from_slice(chosen_bytes);
        self.episodic_ring[idx] = entry;
        self.episodic_cursor = (idx + 1) % cap;
    }

    /// Strongly records an explicit user feedback correction `(raw_keys -> chosen_utf8)`,
    /// evicting any conflicting prior episodic mapping for `raw_keys` and boosting hit count.
    /// Also lifts any prior suppression matching the exact `(raw_keys, chosen_utf8)` pair.
    pub fn teach_episodic(&mut self, raw_keys: &[u8], chosen_utf8: &str, boost_hits: u32) {
        let chosen_bytes = chosen_utf8.as_bytes();
        let cap = self.episodic_ring.len();
        if cap == 0
            || raw_keys.is_empty()
            || chosen_bytes.is_empty()
            || raw_keys.len() > EPISODIC_KEY_CAP
            || chosen_bytes.len() > EPISODIC_VAL_CAP
        {
            return;
        }
        self.suppressed
            .retain(|(k, v)| !(k.as_slice() == raw_keys && v == chosen_utf8));
        let add_hits = boost_hits.max(1);
        let mut matched = false;
        for slot in &mut self.episodic_ring {
            if slot.hits > 0
                && slot.key_len as usize == raw_keys.len()
                && &slot.key[..raw_keys.len()] == raw_keys
            {
                if !matched
                    && slot.val_len as usize == chosen_bytes.len()
                    && &slot.val[..chosen_bytes.len()] == chosen_bytes
                {
                    slot.hits = slot.hits.saturating_add(add_hits);
                    matched = true;
                } else {
                    *slot = EpisodicSlot::default();
                }
            }
        }
        if matched {
            return;
        }
        let idx = self.episodic_cursor % cap;
        let mut entry = EpisodicSlot {
            key_len: raw_keys.len() as u8,
            val_len: chosen_bytes.len() as u8,
            hits: add_hits,
            key: [0u8; EPISODIC_KEY_CAP],
            val: [0u8; EPISODIC_VAL_CAP],
        };
        entry.key[..raw_keys.len()].copy_from_slice(raw_keys);
        entry.val[..chosen_bytes.len()].copy_from_slice(chosen_bytes);
        self.episodic_ring[idx] = entry;
        self.episodic_cursor = (idx + 1) % cap;
    }

    pub fn lookup_episodic(&self, raw_keys: &[u8]) -> Vec<(String, u32)> {
        if raw_keys.is_empty() || raw_keys.len() > EPISODIC_KEY_CAP {
            return Vec::new();
        }
        let mut matches = Vec::new();
        for slot in &self.episodic_ring {
            if slot.hits > 0
                && slot.key_len as usize == raw_keys.len()
                && &slot.key[..raw_keys.len()] == raw_keys
                && let Ok(s) = core::str::from_utf8(&slot.val[..slot.val_len as usize])
                && !self.is_suppressed(raw_keys, s)
            {
                matches.push((s.to_string(), slot.hits));
            }
        }
        matches.sort_by_key(|a| std::cmp::Reverse(a.1));
        matches
    }

    pub fn lookup_episodic_prefix(
        &self,
        raw_prefix: &[u8],
        max_results: usize,
    ) -> Vec<(String, String)> {
        if raw_prefix.is_empty() || raw_prefix.len() > EPISODIC_KEY_CAP || max_results == 0 {
            return Vec::new();
        }
        let cap = self.episodic_ring.len();
        if cap == 0 {
            return Vec::new();
        }
        let mut ranked: Vec<(u32, usize, String, String)> = Vec::new();
        for (idx, slot) in self.episodic_ring.iter().enumerate() {
            let klen = slot.key_len as usize;
            if slot.hits > 0
                && klen >= raw_prefix.len()
                && &slot.key[..raw_prefix.len()] == raw_prefix
                && let Ok(k_str) = core::str::from_utf8(&slot.key[..klen])
                && let Ok(v_str) = core::str::from_utf8(&slot.val[..slot.val_len as usize])
                && !self.is_suppressed(&slot.key[..klen], v_str)
            {
                let age = (self.episodic_cursor + cap - 1 - idx) % cap;
                if !ranked.iter().any(|(_, _, k, v)| k == k_str && v == v_str) {
                    ranked.push((slot.hits, age, k_str.to_string(), v_str.to_string()));
                }
            }
        }
        ranked.sort_by_key(|(hits, age, _, _)| (std::cmp::Reverse(*hits), *age));
        ranked
            .into_iter()
            .take(max_results)
            .map(|(_, _, k, v)| (k, v))
            .collect()
    }

    pub fn episodic_hits(&self, raw_keys: &[u8], target_utf8: &str) -> u32 {
        let target_bytes = target_utf8.as_bytes();
        if raw_keys.is_empty()
            || target_bytes.is_empty()
            || raw_keys.len() > EPISODIC_KEY_CAP
            || target_bytes.len() > EPISODIC_VAL_CAP
            || self.is_suppressed(raw_keys, target_utf8)
        {
            return 0;
        }
        for slot in &self.episodic_ring {
            if slot.hits > 0
                && slot.key_len as usize == raw_keys.len()
                && &slot.key[..raw_keys.len()] == raw_keys
                && slot.val_len as usize == target_bytes.len()
                && &slot.val[..target_bytes.len()] == target_bytes
            {
                return slot.hits;
            }
        }
        0
    }

    pub fn update_on_commit(
        &mut self,
        raw_keys: &[u8],
        chosen_utf8: &str,
        z_trunk: &[f32],
        hidden_states: &[Vec<f32>],
        target_bytes: &[u8],
        lr: f32,
    ) {
        self.record_episodic(raw_keys, chosen_utf8);
        if hidden_states.is_empty() || target_bytes.is_empty() {
            return;
        }
        let r = self.r_fast;
        let db = self.d_byte;
        let dt = self.d_trunk;
        let slot = (self.commit_count as usize) % r;

        let mut active_rows = [false; NIBBLE_ROWS];
        let mut mean_h = vec![0.0f32; db];
        let n_steps = hidden_states.len().min(target_bytes.len());

        for t in 0..n_steps {
            let h = &hidden_states[t];
            let b = target_bytes[t];
            active_rows[(b >> 4) as usize] = true;
            active_rows[16 + b as usize] = true;
            for i in 0..db {
                mean_h[i] += h[i] / (n_steps as f32);
            }
        }

        let h_norm = (dot_f32(&mean_h, &mean_h) + 1e-6).sqrt();
        for v in &mut mean_h {
            *v /= h_norm;
        }
        let z_norm = (dot_f32(z_trunk, z_trunk) + 1e-6).sqrt();

        let step_ctx = lr * 0.25;
        let b_row = &mut self.ctx_b[slot * dt..(slot + 1) * dt];
        for i in 0..dt {
            b_row[i] = b_row[i] * 0.995 + step_ctx * (z_trunk[i] / z_norm);
        }
        for (i, &mh) in mean_h.iter().enumerate().take(db) {
            self.ctx_a[i * r + slot] = self.ctx_a[i * r + slot] * 0.995 + step_ctx * mh;
        }

        let nib_b_row = &mut self.nibble_b[slot * db..(slot + 1) * db];
        for i in 0..db {
            nib_b_row[i] = nib_b_row[i] * 0.99 + lr * mean_h[i];
        }

        let mut row_counts = [0.0f32; NIBBLE_ROWS];
        for &b in &target_bytes[..n_steps] {
            row_counts[(b >> 4) as usize] += 1.0;
            row_counts[16 + b as usize] += 1.0;
        }
        let step_nib = lr * 0.65;
        for row in 0..NIBBLE_ROWS {
            if active_rows[row] {
                let g = sigmoid(row_counts[row] - 0.5) * step_nib;
                self.nibble_a[row * r + slot] += g;
            }
        }

        let na_norm = (dot_f32(&self.nibble_a, &self.nibble_a) + 1e-6).sqrt();
        let max_na_norm = 16.0;
        if na_norm > max_na_norm {
            let s = max_na_norm / na_norm;
            for v in &mut self.nibble_a {
                *v *= s;
            }
        }

        if let Some(ref prot) = self.prot_d3
            && self.prot_d3_rank > 0
        {
            Self::project_nullspace(&mut self.ctx_b, r, dt, prot, self.prot_d3_rank);
            Self::ortho_lowrank_preserve_scale(&mut self.ctx_a, &mut self.ctx_b, db, dt, r);
        }
        if let Some(ref prot) = self.prot_d2
            && self.prot_d2_rank > 0
        {
            Self::project_nullspace(&mut self.nibble_b, r, db, prot, self.prot_d2_rank);
            Self::ortho_lowrank_preserve_scale(
                &mut self.nibble_a,
                &mut self.nibble_b,
                NIBBLE_ROWS,
                db,
                r,
            );
        }

        self.commit_count += 1;
    }

    pub fn export_delta(&self) -> ZbtSessionDelta {
        let ep_cap = self.episodic_ring.len();
        let mut ep_floats = vec![0.0f32; ep_cap * EPISODIC_ROW_FLOATS];
        for (idx, slot) in self.episodic_ring.iter().enumerate() {
            let base = idx * EPISODIC_ROW_FLOATS;
            ep_floats[base] = slot.key_len as f32;
            ep_floats[base + 1] = slot.val_len as f32;
            ep_floats[base + 2] = slot.hits as f32;
            for k in 0..EPISODIC_KEY_CAP {
                ep_floats[base + 3 + k] = slot.key[k] as f32;
            }
            for v in 0..EPISODIC_VAL_CAP {
                ep_floats[base + 3 + EPISODIC_KEY_CAP + v] = slot.val[v] as f32;
            }
        }

        let adapters = vec![
            TensorRecord::from_f32("zbt.ctx_a", vec![self.d_byte, self.r_fast], &self.ctx_a),
            TensorRecord::from_f32("zbt.ctx_b", vec![self.r_fast, self.d_trunk], &self.ctx_b),
            TensorRecord::from_f32(
                "zbt.nibble_a",
                vec![NIBBLE_ROWS, self.r_fast],
                &self.nibble_a,
            ),
            TensorRecord::from_f32(
                "zbt.nibble_b",
                vec![self.r_fast, self.d_byte],
                &self.nibble_b,
            ),
            TensorRecord::from_f32(
                "zbt.episodic_ring",
                vec![ep_cap, EPISODIC_ROW_FLOATS],
                &ep_floats,
            ),
        ];

        ZbtSessionDelta {
            preset: self.preset.clone(),
            r_fast: self.r_fast as u32,
            commit_count: self.commit_count,
            adapters,
        }
    }

    pub fn import_delta(&mut self, delta: &ZbtSessionDelta) -> Result<(), String> {
        if delta.preset != self.preset {
            return Err(format!(
                "ZBT preset mismatch: engine={}, delta={}",
                self.preset, delta.preset
            ));
        }
        if delta.r_fast as usize != self.r_fast {
            return Err(format!(
                "ZBT r_fast mismatch: engine={}, delta={}",
                self.r_fast, delta.r_fast
            ));
        }
        let get = |name: &str, expected: usize| -> Result<Vec<f32>, String> {
            let rec = delta
                .adapters
                .iter()
                .find(|t| t.name == name)
                .ok_or_else(|| format!("missing ZBT adapter tensor: {name}"))?;
            let vals = rec.decode_to_f32().map_err(|e| e.to_string())?;
            if vals.len() != expected {
                return Err(format!(
                    "ZBT adapter {name} length mismatch: expected {expected}, got {}",
                    vals.len()
                ));
            }
            Ok(vals)
        };
        self.ctx_a = get("zbt.ctx_a", self.d_byte * self.r_fast)?;
        self.ctx_b = get("zbt.ctx_b", self.r_fast * self.d_trunk)?;
        self.nibble_a = get("zbt.nibble_a", NIBBLE_ROWS * self.r_fast)?;
        self.nibble_b = get("zbt.nibble_b", self.r_fast * self.d_byte)?;
        if let Some(rec) = delta
            .adapters
            .iter()
            .find(|t| t.name == "zbt.episodic_ring")
            && let Ok(ep_floats) = rec.decode_to_f32()
            && ep_floats.len().is_multiple_of(EPISODIC_ROW_FLOATS)
        {
            let target_cap = self
                .episodic_ring
                .len()
                .max(self.r_fast.max(MIN_EPISODIC_SLOTS));
            let saved_rows = ep_floats.len() / EPISODIC_ROW_FLOATS;
            self.episodic_ring.clear();
            self.episodic_ring
                .resize(target_cap, EpisodicSlot::default());
            let copy_rows = saved_rows.min(target_cap);
            for idx in 0..copy_rows {
                let slot = &mut self.episodic_ring[idx];
                let base = idx * EPISODIC_ROW_FLOATS;
                slot.key_len = (ep_floats[base] as u8).min(EPISODIC_KEY_CAP as u8);
                slot.val_len = (ep_floats[base + 1] as u8).min(EPISODIC_VAL_CAP as u8);
                slot.hits = ep_floats[base + 2].max(0.0) as u32;
                for k in 0..EPISODIC_KEY_CAP {
                    slot.key[k] = ep_floats[base + 3 + k] as u8;
                }
                for v in 0..EPISODIC_VAL_CAP {
                    slot.val[v] = ep_floats[base + 3 + EPISODIC_KEY_CAP + v] as u8;
                }
            }
            self.episodic_cursor = (delta.commit_count as usize) % target_cap;
        }
        self.commit_count = delta.commit_count;
        Ok(())
    }
}
