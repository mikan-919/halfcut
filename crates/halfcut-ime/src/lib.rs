#![forbid(unsafe_code)]

//! Halfcut IME session state machine, candidate deduplication, and
//! deterministic romaji/kana/ASCII fallback previews.

pub mod romaji_fallback;

use halfcut_engine::{ConvertOptions, HalfcutEngine};

pub const MAX_PREEDIT_BYTES: usize = 128;
const NEURAL_CONFIDENCE_FLOOR_PER_BYTE: f32 = -2.8;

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
    opts: ConvertOptions,
    phase: ImePhase,
    raw_preedit: String,
    display_preedit: String,
    candidates: Vec<String>,
    selected_idx: usize,
}

impl ImeSession {
    pub fn new(engine: HalfcutEngine) -> Self {
        Self::with_options(engine, ConvertOptions::default())
    }

    pub fn with_options(engine: HalfcutEngine, opts: ConvertOptions) -> Self {
        Self {
            engine,
            opts,
            phase: ImePhase::Idle,
            raw_preedit: String::new(),
            display_preedit: String::new(),
            candidates: Vec::new(),
            selected_idx: 0,
        }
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
        let opts = ConvertOptions {
            top_k: k,
            ..self.opts.clone()
        };
        let neural = self.engine.convert_preedit(raw_keys.as_bytes(), &opts);
        let mut out = build_ranked_candidates(raw_keys, &neural);
        out.truncate(k);
        out
    }

    pub fn commit_explicit(&mut self, raw_keys: &str, committed_text: &str) {
        self.engine
            .commit_clause(raw_keys.as_bytes(), committed_text);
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
                self.refresh_candidates();
                ImeOutcome::Updated(self.view())
            }
            _ => ImeOutcome::PassThrough,
        }
    }

    fn handle_composing(&mut self, key: KeyInput) -> ImeOutcome {
        match key {
            KeyInput::Char(c) if is_printable_ascii(c) => {
                if self.raw_preedit.len() + c.len_utf8() > MAX_PREEDIT_BYTES {
                    let committed = self.commit_current_selection();
                    self.phase = ImePhase::Composing;
                    self.raw_preedit.push(c);
                    self.refresh_candidates();
                    ImeOutcome::Committed {
                        text: committed,
                        view: self.view(),
                    }
                } else {
                    self.raw_preedit.push(c);
                    self.refresh_candidates();
                    ImeOutcome::Updated(self.view())
                }
            }
            KeyInput::Char(_) => ImeOutcome::PassThrough,
            KeyInput::Space | KeyInput::Tab => {
                self.phase = ImePhase::Selecting;
                self.refresh_candidates();
                if !self.candidates.is_empty() {
                    self.selected_idx = (self.selected_idx + 1) % self.candidates.len();
                }
                self.sync_display_preedit();
                ImeOutcome::Updated(self.view())
            }
            KeyInput::CandidateIndex(idx) => self.commit_candidate_at(idx),
            KeyInput::Backspace => {
                self.raw_preedit.pop();
                if self.raw_preedit.is_empty() {
                    self.clear_preedit_state();
                } else {
                    self.refresh_candidates();
                }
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
                self.refresh_candidates();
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
                self.selected_idx = 0;
                self.sync_display_preedit();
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
                self.clear_preedit_state();
                ImeOutcome::Cancelled(self.view())
            }
        }
    }

    fn commit_candidate_at(&mut self, idx: usize) -> ImeOutcome {
        if let Some(chosen) = self.candidates.get(idx).cloned() {
            self.engine
                .commit_clause(self.raw_preedit.as_bytes(), &chosen);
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
            .unwrap_or_else(|| self.raw_preedit.clone());
        self.engine
            .commit_clause(self.raw_preedit.as_bytes(), &chosen);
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

    fn refresh_candidates(&mut self) {
        if self.raw_preedit.is_empty() {
            self.candidates.clear();
            self.display_preedit.clear();
            self.selected_idx = 0;
            return;
        }

        let active_opts = if self.phase == ImePhase::Composing {
            ConvertOptions {
                top_k: 1,
                ..self.opts.clone()
            }
        } else {
            self.opts.clone()
        };
        let neural = self
            .engine
            .convert_preedit(self.raw_preedit.as_bytes(), &active_opts);
        self.candidates = build_ranked_candidates(&self.raw_preedit, &neural);

        if self.phase == ImePhase::Composing {
            self.selected_idx = 0;
        } else if !self.candidates.is_empty() {
            self.selected_idx = self.selected_idx.min(self.candidates.len() - 1);
        } else {
            self.selected_idx = 0;
        }
        self.sync_display_preedit();
    }

    fn sync_display_preedit(&mut self) {
        self.display_preedit = self
            .candidates
            .get(self.selected_idx)
            .cloned()
            .unwrap_or_else(|| self.raw_preedit.clone());
    }
}

fn build_ranked_candidates(
    raw_preedit: &str,
    neural: &[halfcut_engine::ConversionCandidate],
) -> Vec<String> {
    let mut deduped: Vec<String> = Vec::with_capacity(neural.len() + 3);
    for cand in neural {
        if !cand.text.is_empty() {
            let avg_lp = cand.score / (cand.text.len().max(1) as f32);
            if avg_lp >= NEURAL_CONFIDENCE_FLOOR_PER_BYTE {
                push_unique(&mut deduped, cand.text.clone());
            }
        }
    }

    let hira = romaji_fallback::romaji_to_hiragana_best_effort(raw_preedit);
    let kata = romaji_fallback::hiragana_to_katakana(&hira);
    push_unique(&mut deduped, hira);
    push_unique(&mut deduped, kata);
    push_unique(&mut deduped, raw_preedit.to_string());
    deduped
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
    fn composing_space_tab_cycling_and_enter_commit() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        assert_eq!(session.view().display_preedit, "今日は");
        session.handle_key(KeyInput::Space);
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
        assert_eq!(text, "こんにちは");
        assert_eq!(view.raw_preedit, "a");
    }

    #[test]
    fn candidate_index_commits_immediately() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        for ch in "konnichiha".chars() {
            session.handle_key(KeyInput::Char(ch));
        }
        let ImeOutcome::Committed { text, .. } = session.handle_key(KeyInput::CandidateIndex(3))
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
    fn escape_cancels_without_committing() {
        let mut session = ImeSession::new(make_engine_with_konnichiha());
        session.handle_key(KeyInput::Char('k'));
        let ImeOutcome::Cancelled(v) = session.handle_key(KeyInput::Escape) else {
            panic!("expected Cancelled");
        };
        assert_eq!(v.phase, ImePhase::Idle);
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
