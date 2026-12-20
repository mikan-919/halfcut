#![forbid(unsafe_code)]

//! Halfcut IME session state machine:
//! - Deterministic zero-latency Romaji-to-Hiragana composing preview (`tte` -> `って`)
//! - Exact-reading Mozc OSS dictionary Viterbi + Backward A* lattice conversion (0% hallucination)
//! - `Galois-03a` O(1)-memory neural context reranking & ZBT online user vocabulary plasticity
//! - Isolated consonant-shorthand rescue (`nhng` -> `日本語`, `rgt` -> `ありがとう`)

pub mod lattice;
pub mod romaji_fallback;

use std::sync::Arc;

use halfcut_engine::{ConvertOptions, HalfcutEngine};

use crate::lattice::{LatticePath, MozcLatticeDict};

pub const MAX_PREEDIT_BYTES: usize = 192;
const SHORTHAND_CONFIDENCE_FLOOR_PER_BYTE: f32 = -1.55;
const FALLBACK_CONFIDENCE_FLOOR_PER_BYTE: f32 = -2.80;
const MOZC_COST_PER_NAT: f32 = 650.0;
const NEURAL_RERANK_WEIGHT: f32 = 0.72;
const KANJI_BYTE_ENTROPY_COMPENSATION_NATS: f32 = 1.05;
const MAX_NEURAL_RERANK_PATHS: usize = 6;
const MAX_CHUNK_READING_CHARS: usize = 10;
const CHUNK_AMBIGUITY_COST_WINDOW: i64 = 1_800;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyInput {
    Char(char),
    Backspace,
    Space,
    Tab,
    Enter,
    Escape,
    CandidateIndex(usize),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum ImePhase {
    Idle,
    Composing,
    Selecting,
}

#[derive(Clone, PartialEq, Debug)]
pub struct ImeView {
    pub phase: ImePhase,
    pub raw_preedit: String,
    pub display_preedit: String,
    pub candidates: Vec<String>,
    pub selected_idx: usize,
}

#[derive(Clone, PartialEq, Debug)]
pub enum ImeOutcome {
    PassThrough,
    Updated(ImeView),
    Committed { text: String, view: ImeView },
    Cancelled(ImeView),
}

pub struct ImeSession {
    engine: HalfcutEngine,
    dict: Option<Arc<MozcLatticeDict>>,
    opts: ConvertOptions,
    phase: ImePhase,
    raw_preedit: String,
    display_preedit: String,
    candidates: Vec<String>,
    selected_idx: usize,
}

impl ImeSession {
    pub fn new(engine: HalfcutEngine) -> Self {
        Self::with_options_and_dict(engine, ConvertOptions::default(), None)
    }

    pub fn with_dictionary(engine: HalfcutEngine, dict: Option<Arc<MozcLatticeDict>>) -> Self {
        Self::with_options_and_dict(engine, ConvertOptions::default(), dict)
    }

    pub fn with_options(engine: HalfcutEngine, opts: ConvertOptions) -> Self {
        Self::with_options_and_dict(engine, opts, None)
    }

    pub fn with_options_and_dict(
        engine: HalfcutEngine,
        opts: ConvertOptions,
        dict: Option<Arc<MozcLatticeDict>>,
    ) -> Self {
        Self {
            engine,
            dict,
            opts,
            phase: ImePhase::Idle,
            raw_preedit: String::new(),
            display_preedit: String::new(),
            candidates: Vec::new(),
            selected_idx: 0,
        }
    }

    pub fn dictionary(&self) -> Option<&Arc<MozcLatticeDict>> {
        self.dict.as_ref()
    }

    pub fn set_dictionary(&mut self, dict: Option<Arc<MozcLatticeDict>>) {
        self.dict = dict;
    }

    pub fn handle_key(&mut self, key: KeyInput) -> ImeOutcome {
        match self.phase {
            ImePhase::Idle => self.handle_idle(key),
            ImePhase::Composing => self.handle_composing(key),
            ImePhase::Selecting => self.handle_selecting(key),
        }
    }

    pub fn convert_once(&mut self, raw_keys: &str, top_k: usize) -> Vec<String> {
        let k = top_k.max(1);
        let mut out = self.compute_ranked_candidates(raw_keys, k);
        out.truncate(k);
        out
    }

    pub fn commit_explicit(&mut self, raw_keys: &str, committed_text: &str) {
        self.commit_to_engine(raw_keys, committed_text);
    }

    pub fn view(&self) -> ImeView {
        ImeView {
            phase: self.phase.clone(),
            raw_preedit: self.raw_preedit.clone(),
            display_preedit: self.display_preedit.clone(),
            candidates: self.candidates.clone(),
            selected_idx: self.selected_idx,
        }
    }

    pub fn reset_preedit(&mut self) -> ImeView {
        self.clear_preedit_state();
        self.view()
    }

    pub fn reset_all(&mut self) {
        self.clear_preedit_state();
        self.engine.reset_session();
    }

    pub fn engine(&self) -> &HalfcutEngine {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut HalfcutEngine {
        &mut self.engine
    }

    fn handle_idle(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                self.phase = ImePhase::Composing;
                self.raw_preedit.push(c);
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            _ => ImeOutcome::PassThrough,
        }
    }

    fn handle_composing(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                if self.raw_preedit.len() + c.len_utf8() > MAX_PREEDIT_BYTES {
                    // Auto-commit current composing clause via conversion before starting overflow
                    self.populate_selecting_candidates();
                    let committed = self.commit_current_selection();
                    self.phase = ImePhase::Composing;
                    self.raw_preedit.push(c);
                    self.update_composing_preview();
                    ImeOutcome::Committed {
                        text: committed,
                        view: self.view(),
                    }
                } else {
                    self.raw_preedit.push(c);
                    self.update_composing_preview();
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Space | KeyInput::Tab => {
                // First Space/Tab press transitions from Composing (Hiragana preview) to
                // Selecting at `selected_idx = 0` (#1 best conversion!).
                self.phase = ImePhase::Selecting;
                self.populate_selecting_candidates();
                self.selected_idx = 0;
                self.sync_display_preedit();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::CandidateIndex(idx) => {
                self.populate_selecting_candidates();
                self.commit_candidate_at(idx)
            }
            KeyInput::Backspace => {
                self.raw_preedit.pop();
                if self.raw_preedit.is_empty() {
                    self.clear_preedit_state();
                } else {
                    self.update_composing_preview();
                }
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Enter => {
                // Standard Japanese IME semantics: pressing Enter directly during Composing
                // commits the displayed Hiragana preedit (`tte` + Enter -> `って`,
                // `imasen` + Enter -> `いません` / `いませn` -> resolve trailing 'n' cleanly!).
                let chosen = romaji_fallback::romaji_to_hiragana_for_convert(&self.raw_preedit);
                let raw = self.raw_preedit.clone();
                self.commit_to_engine(&raw, &chosen);
                self.clear_preedit_state();
                ImeOutcome::Committed {
                    text: chosen,
                    view: self.view(),
                }
            }
            KeyInput::Escape => {
                self.clear_preedit_state();
                ImeOutcome::Cancelled(self.view())
            }
        }
    }

    fn handle_selecting(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                let committed = self.commit_current_selection();
                self.phase = ImePhase::Composing;
                self.raw_preedit.push(c);
                self.update_composing_preview();
                ImeOutcome::Committed {
                    text: committed,
                    view: self.view(),
                }
            }
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Space | KeyInput::Tab => {
                if !self.candidates.is_empty() {
                    self.selected_idx = (self.selected_idx + 1) % self.candidates.len();
                }
                self.sync_display_preedit();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::CandidateIndex(idx) => self.commit_candidate_at(idx),
            KeyInput::Backspace => {
                self.phase = ImePhase::Composing;
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::Enter => {
                let text = self.commit_current_selection();
                ImeOutcome::Committed {
                    text,
                    view: self.view(),
                }
            }
            KeyInput::Escape => {
                // First Escape from Selecting returns to Hiragana Composing without losing typed keys!
                self.phase = ImePhase::Composing;
                self.update_composing_preview();
                ImeOutcome::Updated(self.view())
            }
        }
    }

    fn update_composing_preview(&mut self) {
        if self.raw_preedit.is_empty() {
            self.display_preedit.clear();
            self.candidates.clear();
            self.selected_idx = 0;
            return;
        }
        let hira = romaji_fallback::romaji_to_hiragana_best_effort(&self.raw_preedit);
        self.display_preedit.clone_from(&hira);
        self.candidates.clear();
        push_unique(&mut self.candidates, hira);
        self.selected_idx = 0;
    }

    fn populate_selecting_candidates(&mut self) {
        if self.raw_preedit.is_empty() {
            self.candidates.clear();
            self.display_preedit.clear();
            self.selected_idx = 0;
            return;
        }
        let raw = self.raw_preedit.clone();
        let top_k = self.opts.top_k.max(6);
        self.candidates = self.compute_ranked_candidates(&raw, top_k);
        if !self.candidates.is_empty() {
            self.selected_idx = self.selected_idx.min(self.candidates.len() - 1);
        } else {
            self.selected_idx = 0;
        }
    }

    fn commit_to_engine(&mut self, raw_keys: &str, chosen: &str) {
        // Keep ZBT updates inside Galois-03a's in-distribution clause window (`<= 64` bytes).
        if raw_keys.len() <= 64 && chosen.len() <= 128 {
            self.engine.commit_clause(raw_keys.as_bytes(), chosen);
        }
    }

    fn commit_candidate_at(&mut self, idx: usize) -> ImeOutcome {
        if let Some(chosen) = self.candidates.get(idx).cloned() {
            let raw = self.raw_preedit.clone();
            self.commit_to_engine(&raw, &chosen);
            self.clear_preedit_state();
            ImeOutcome::Committed {
                text: chosen,
                view: self.view(),
            }
        } else {
            ImeOutcome::Updated(self.view())
        }
    }

    fn commit_current_selection(&mut self) -> String {
        let chosen = self
            .candidates
            .get(self.selected_idx)
            .cloned()
            .unwrap_or_else(|| romaji_fallback::romaji_to_hiragana_for_convert(&self.raw_preedit));
        let raw = self.raw_preedit.clone();
        self.commit_to_engine(&raw, &chosen);
        self.clear_preedit_state();
        chosen
    }

    fn clear_preedit_state(&mut self) {
        self.phase = ImePhase::Idle;
        self.raw_preedit.clear();
        self.display_preedit.clear();
        self.candidates.clear();
        self.selected_idx = 0;
    }

    fn sync_display_preedit(&mut self) {
        self.display_preedit = self
            .candidates
            .get(self.selected_idx)
            .cloned()
            .unwrap_or_else(|| self.raw_preedit.clone());
    }

    fn compute_ranked_candidates(&mut self, raw_preedit: &str, top_k: usize) -> Vec<String> {
        let yomi = romaji_fallback::romaji_to_hiragana_for_convert(raw_preedit);
        let kata = romaji_fallback::hiragana_to_katakana(&yomi);
        let shorthand_mode = romaji_fallback::is_pure_consonant_skeleton(raw_preedit)
            || romaji_fallback::has_unparsed_lowercase_consonants(raw_preedit, &yomi);

        let mut deduped: Vec<String> = Vec::with_capacity(top_k + 4);

        // 1. User ZBT Episodic Fast Memory exact matches always take top priority!
        for (ep_text, _hits) in self.engine.lookup_episodic(raw_preedit.as_bytes()) {
            push_unique(&mut deduped, ep_text);
        }
        if yomi != raw_preedit {
            for (ep_text, _hits) in self.engine.lookup_episodic(yomi.as_bytes()) {
                push_unique(&mut deduped, ep_text);
            }
        }

        // 2. Shorthand / vowel-omission neural rescue (`nhng` -> `日本語`, `rgt` -> `ありがとう`)
        //    ONLY when input contains unparsed consonant skeletons — NEVER interferes with
        //    standard Romaji like `tte` -> `って` or `tanniseidogawarui` -> `単に精度が悪い`!
        if shorthand_mode {
            let rescue_opts = ConvertOptions {
                top_k: top_k.max(4),
                max_output_bytes: (raw_preedit.len() * 6 + 12).min(72),
                ..self.opts.clone()
            };
            let dict_clone = self.dict.clone();
            let neural = self
                .engine
                .convert_preedit(raw_preedit.as_bytes(), &rescue_opts);
            for cand in neural {
                if cand.text.is_empty() {
                    continue;
                }
                let avg_lp = cand.score / (cand.text.len().max(1) as f32);
                let floor = if dict_clone.is_some() {
                    SHORTHAND_CONFIDENCE_FLOOR_PER_BYTE
                } else {
                    FALLBACK_CONFIDENCE_FLOOR_PER_BYTE
                };
                if avg_lp < floor {
                    continue;
                }
                if let Some(ref d) = dict_clone
                    && !cand.text.chars().all(|ch| d.is_valid_daily_char(ch))
                {
                    continue;
                }
                push_unique(&mut deduped, cand.text);
            }
            push_unique(&mut deduped, yomi);
            push_unique(&mut deduped, kata);
            push_unique(&mut deduped, raw_preedit.to_string());
            return deduped;
        }

        // 3. Exact-Reading Mozc OSS Viterbi Lattice + Galois-03a O(1) Neural Context Reranker!
        if let Some(dict) = self.dict.clone() {
            let yomi_chars = yomi.chars().count();
            let nbest_count = if yomi_chars <= 11 && raw_preedit.len() <= 26 {
                (top_k * 2).clamp(MAX_NEURAL_RERANK_PATHS, 10)
            } else {
                3
            };
            let lattice_paths = dict.convert_nbest(&yomi, nbest_count);
            if !lattice_paths.is_empty() {
                let reranked =
                    self.rerank_lattice_with_galois(&dict, raw_preedit, &yomi, &lattice_paths);
                for text in reranked {
                    push_unique(&mut deduped, text);
                }
            }
        } else {
            // Fallback when running without `.hcdict` (e.g. standalone micro tests)
            let active_opts = ConvertOptions {
                top_k: top_k.max(4),
                ..self.opts.clone()
            };
            let neural = self
                .engine
                .convert_preedit(raw_preedit.as_bytes(), &active_opts);
            for cand in neural {
                if !cand.text.is_empty() {
                    let avg_lp = cand.score / (cand.text.len().max(1) as f32);
                    if avg_lp >= FALLBACK_CONFIDENCE_FLOOR_PER_BYTE {
                        push_unique(&mut deduped, cand.text);
                    }
                }
            }
        }

        // 4. Deterministic Hiragana, Katakana, and Raw ASCII fallbacks
        push_unique(&mut deduped, yomi);
        push_unique(&mut deduped, kata);
        push_unique(&mut deduped, raw_preedit.to_string());
        deduped
    }

    /// Reranks exact-reading Mozc lattice N-best paths using `Galois-03a` neural log-likelihood.
    ///
    /// - Short clauses (`<= 11` reading chars): scores all top N-best candidates in a single
    ///   shared-prefix `score_candidates_shared_prefix` pass (`< 5 ms`).
    /// - Multi-clause sentences (`> 11` reading chars): decomposes the 1-best grammatical Viterbi
    ///   segmentation into `<= 10`-char reading chunks and reranks each ambiguous chunk
    ///   independently with `score_candidates_shared_prefix`, assembling the per-clause contextual
    ///   optimum in `O(M)` linear time instead of `O(2^M)` global combinations (`< 25 ms`).
    fn rerank_lattice_with_galois(
        &self,
        dict: &MozcLatticeDict,
        raw_preedit: &str,
        yomi: &str,
        paths: &[LatticePath],
    ) -> Vec<String> {
        if paths.is_empty() {
            return Vec::new();
        }

        let yomi_chars = yomi.chars().count();
        if yomi_chars <= 11 && raw_preedit.len() <= 26 {
            if paths.len() == 1 {
                return vec![paths[0].surface.clone()];
            }
            let eval_count = paths.len().min(MAX_NEURAL_RERANK_PATHS);
            let targets: Vec<String> = paths[..eval_count]
                .iter()
                .map(|p| p.surface.clone())
                .collect();
            let raw_scores = self
                .engine
                .score_candidates_shared_prefix(raw_preedit.as_bytes(), &targets);
            let adj_scores: Vec<f32> = raw_scores
                .into_iter()
                .zip(targets.iter())
                .map(|(lp, surf)| {
                    lp + (count_cjk_kanji(surf) as f32) * KANJI_BYTE_ENTROPY_COMPENSATION_NATS
                })
                .collect();
            let max_adj = adj_scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);

            let mut scored_indices: Vec<(usize, f32)> = Vec::with_capacity(paths.len());
            for (idx, path) in paths.iter().enumerate() {
                let mozc_nats = -(path.total_cost as f32) / MOZC_COST_PER_NAT;
                let neural_bonus = if idx < adj_scores.len() && max_adj.is_finite() {
                    (adj_scores[idx] - max_adj).clamp(-6.0, 0.0) * NEURAL_RERANK_WEIGHT
                } else {
                    -6.0 * NEURAL_RERANK_WEIGHT
                };
                scored_indices.push((idx, mozc_nats + neural_bonus));
            }
            scored_indices
                .sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
            return scored_indices
                .into_iter()
                .map(|(idx, _)| paths[idx].surface.clone())
                .collect();
        }

        // Factorized per-chunk reranking for long multi-clause inputs (`O(M)` chunks)
        let base_chunks = group_segments_into_chunks(&paths[0].segments, MAX_CHUNK_READING_CHARS);
        let mut winning_chunks: Vec<String> = Vec::with_capacity(base_chunks.len());
        // (chunk_idx, runner_up_surface, score_gap)
        let mut runner_ups: Vec<(usize, String, f32)> = Vec::new();

        for (c_idx, (c_yomi, c_default_surf)) in base_chunks.iter().enumerate() {
            let local_paths = dict.convert_nbest(c_yomi, 4);
            let best_cost = local_paths.first().map_or(0, |p| p.total_cost);
            let contenders: Vec<&LatticePath> = local_paths
                .iter()
                .filter(|p| p.total_cost - best_cost <= CHUNK_AMBIGUITY_COST_WINDOW)
                .take(4)
                .collect();

            if contenders.len() <= 1 {
                winning_chunks.push(
                    contenders
                        .first()
                        .map_or_else(|| c_default_surf.clone(), |p| p.surface.clone()),
                );
                continue;
            }

            let c_rom = romaji_fallback::hiragana_to_canonical_romaji(c_yomi);
            let targets: Vec<String> = contenders.iter().map(|p| p.surface.clone()).collect();
            let raw_scores = self
                .engine
                .score_candidates_shared_prefix(c_rom.as_bytes(), &targets);
            let adj_scores: Vec<f32> = raw_scores
                .into_iter()
                .zip(targets.iter())
                .map(|(lp, surf)| {
                    lp + (count_cjk_kanji(surf) as f32) * KANJI_BYTE_ENTROPY_COMPENSATION_NATS
                })
                .collect();
            let max_adj = adj_scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);

            let mut ranked_local: Vec<(usize, f32)> = contenders
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let mozc_nats = -(p.total_cost as f32) / MOZC_COST_PER_NAT;
                    let n_bonus = if max_adj.is_finite() {
                        (adj_scores[i] - max_adj).clamp(-6.0, 0.0) * NEURAL_RERANK_WEIGHT
                    } else {
                        0.0
                    };
                    (i, mozc_nats + n_bonus)
                })
                .collect();
            ranked_local.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

            let win_i = ranked_local[0].0;
            let win_score = ranked_local[0].1;
            winning_chunks.push(contenders[win_i].surface.clone());

            if let Some(&(second_i, second_score)) = ranked_local.get(1) {
                runner_ups.push((
                    c_idx,
                    contenders[second_i].surface.clone(),
                    (win_score - second_score).max(0.0),
                ));
            }
        }

        let mut out: Vec<String> = Vec::with_capacity(paths.len() + runner_ups.len() + 1);
        push_unique(&mut out, winning_chunks.concat());

        // Single-clause runner-up variations ordered from closest contest to widest
        runner_ups.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap_or(std::cmp::Ordering::Equal));
        for (c_idx, alt_surf, _) in runner_ups {
            let mut variant = winning_chunks.clone();
            variant[c_idx] = alt_surf;
            push_unique(&mut out, variant.concat());
        }

        for p in paths {
            push_unique(&mut out, p.surface.clone());
        }
        out
    }
}

fn group_segments_into_chunks(
    segments: &[crate::lattice::LatticeSegment],
    max_chars: usize,
) -> Vec<(String, String)> {
    let mut chunks = Vec::new();
    let mut cur_yomi = String::new();
    let mut cur_surf = String::new();
    let mut cur_chars = 0usize;

    for seg in segments {
        let seg_chars = seg.reading.chars().count();
        if cur_chars > 0 && cur_chars + seg_chars > max_chars {
            chunks.push((std::mem::take(&mut cur_yomi), std::mem::take(&mut cur_surf)));
            cur_chars = 0;
        }
        cur_yomi.push_str(&seg.reading);
        cur_surf.push_str(&seg.surface);
        cur_chars += seg_chars;
    }
    if !cur_yomi.is_empty() {
        chunks.push((cur_yomi, cur_surf));
    }
    chunks
}

#[inline]
fn count_cjk_kanji(s: &str) -> usize {
    s.chars()
        .filter(|&c| ('\u{4E00}'..='\u{9FFF}').contains(&c) || c == '々')
        .count()
}

#[inline]
fn is_printable_ascii(c: char) -> bool {
    ('!'..='~').contains(&c)
}

#[inline]
fn push_unique(list: &mut Vec<String>, item: String) {
    if !item.is_empty() && !list.contains(&item) {
        list.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_engine_with_konnichiha() -> HalfcutEngine {
        let mut engine = HalfcutEngine::new_random_micro(42);
        engine.commit_clause(b"konnichiha", "今日は");
        engine.reset_session();
        engine
    }

    #[test]
    fn idle_passthrough_for_non_printable_and_controls() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        assert_eq!(session.handle_key(KeyInput::Space), ImeOutcome::PassThrough);
        assert_eq!(session.view().phase, ImePhase::Idle);
    }

    #[test]
    fn composing_displays_clean_hiragana_and_enter_commits_tte_directly() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "tte".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().phase, ImePhase::Composing);
        assert_eq!(session.view().display_preedit, "って");
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "って");
    }

    #[test]
    fn composing_space_tab_cycling_and_enter_commit() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        // Composing shows clean deterministic Hiragana without mid-typing kanji jitter
        assert_eq!(session.view().display_preedit, "こんにちは");
        // First Space selects candidate #1 ("今日は" from ZBT episodic memory)
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "今日は");
        // Second Space -> "こんにちは", Tab -> "コンニチハ"
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().display_preedit, "こんにちは");
        session.handle_key(KeyInput::Tab);
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::Enter) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "コンニチハ");
    }

    #[test]
    fn selecting_next_letter_auto_commits_and_starts_new_preedit() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let ImeOutcome::Committed { text, view } = session.handle_key(KeyInput::Char('a')) else {
            panic!("expected Committed");
        };
        assert_eq!(text, "今日は");
        assert_eq!(view.raw_preedit, "a");
        assert_eq!(view.display_preedit, "あ");
    }

    #[test]
    fn candidate_index_commits_immediately() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        session.handle_key(KeyInput::Space);
        let last_idx = session.view().candidates.len() - 1;
        let ImeOutcome::Committed { text, .. } =
            session.handle_key(KeyInput::CandidateIndex(last_idx))
        else {
            panic!("expected Committed");
        };
        assert_eq!(text, "konnichiha");
    }

    #[test]
    fn backspace_from_selecting_to_composing_to_empty_idle() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        session.handle_key(KeyInput::Char('k'));
        session.handle_key(KeyInput::Char('a'));
        session.handle_key(KeyInput::Space);
        session.handle_key(KeyInput::Backspace);
        assert_eq!(session.view().phase, ImePhase::Composing);
        session.handle_key(KeyInput::Backspace);
        session.handle_key(KeyInput::Backspace);
        assert_eq!(session.view().phase, ImePhase::Idle);
    }

    #[test]
    fn escape_cancels_composing_and_reverts_selecting() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        session.handle_key(KeyInput::Char('k'));
        session.handle_key(KeyInput::Char('a'));
        session.handle_key(KeyInput::Space);
        assert_eq!(session.view().phase, ImePhase::Selecting);

        // First Escape reverts Selecting -> Composing ("か")
        let ImeOutcome::Updated(v1) = session.handle_key(KeyInput::Escape) else {
            panic!("expected Updated back to Composing");
        };
        assert_eq!(v1.phase, ImePhase::Composing);
        assert_eq!(v1.display_preedit, "か");

        // Second Escape cancels Composing -> Idle
        let ImeOutcome::Cancelled(v2) = session.handle_key(KeyInput::Escape) else {
            panic!("expected Cancelled");
        };
        assert_eq!(v2.phase, ImePhase::Idle);
    }

    #[test]
    fn max_preedit_bytes_auto_commits_before_overflow() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        for _ in 0..MAX_PREEDIT_BYTES {
            session.handle_key(KeyInput::Char('a'));
        }
        let out = session.handle_key(KeyInput::Char('b'));
        assert!(matches!(out, ImeOutcome::Committed { .. }));
    }

    #[test]
    fn ascii_identifier_fallback_is_preserved_and_deduped() {
        let mut session = ImeSession::new(HalfcutEngine::new_random_micro(42));
        for ch in "kntw".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().candidates, vec!["kntw".to_string()]);
    }
}
