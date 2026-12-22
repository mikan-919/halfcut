//! Platform-independent candidate popup & forced-mode HUD layout geometry.
//!
//! Actual visual rendering is performed out-of-process by genuine Microsoft WinUI 3
//! (`halfcut_ui_host.exe`, `CandidateWindow.xaml` with `DesktopAcrylicBackdrop`).

use crate::translit::ForcedModeBadge;
use crate::win32_theme::{BASE_DPI, scale_px};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ScreenRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl ScreenRect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

pub const MAX_VISIBLE_CANDIDATES: usize = 9;
pub const POPUP_MODE_BAR_HEIGHT_PX: i32 = 34;
pub const POPUP_COMPACT_HUD_HEIGHT_PX: i32 = 38;
pub const POPUP_ROW_HEIGHT_PX: i32 = 34;
pub const POPUP_PADDING_X_PX: i32 = 12;
pub const POPUP_PADDING_Y_PX: i32 = 8;
pub const POPUP_FOOTER_HEIGHT_PX: i32 = 26;
pub const POPUP_MIN_WIDTH_PX: i32 = 316;
pub const POPUP_MAX_WIDTH_PX: i32 = 560;
pub const POPUP_CARET_GAP_PX: i32 = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidatePopupLayout {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub selected: usize,
    pub formatted_rows: Vec<String>,
    pub raw_items: Vec<String>,
    pub total_items: usize,
    pub dpi: u32,
    pub active_mode: ForcedModeBadge,
    pub compact_mode_only: bool,
    pub flipped_above_caret: bool,
}

fn clamp_popup_rect(
    caret_rect: ScreenRect,
    work_area: ScreenRect,
    width: i32,
    height: i32,
) -> (i32, i32, bool) {
    let valid_work = work_area.width() > 0 && work_area.height() > 0;
    let mut x = caret_rect.left;
    let mut y = caret_rect.bottom + POPUP_CARET_GAP_PX;
    let mut flipped_above_caret = false;

    if valid_work {
        if y + height > work_area.bottom {
            let above_y = caret_rect.top - height - POPUP_CARET_GAP_PX;
            if above_y >= work_area.top {
                y = above_y;
                flipped_above_caret = true;
            } else {
                y = (work_area.bottom - height).max(work_area.top);
            }
        }
        if y < work_area.top {
            y = work_area.top;
        }
        if x + width > work_area.right {
            x = (work_area.right - width).max(work_area.left);
        }
        if x < work_area.left {
            x = work_area.left;
        }
    }
    (x, y, flipped_above_caret)
}

impl CandidatePopupLayout {
    /// Computes deterministic 96-DPI popup placement relative to `caret_rect`, flipping above the
    /// caret when overflowing `work_area.bottom` and clamping horizontally inside `work_area`.
    pub fn compute(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
    ) -> Option<Self> {
        Self::compute_with_dpi(caret_rect, work_area, items, selected, BASE_DPI)
    }

    /// Per-Monitor DPI-aware variant of [`Self::compute`].
    pub fn compute_with_dpi(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
        dpi: u32,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let visible_count = items.len().min(MAX_VISIBLE_CANDIDATES);
        let clamped_selected = selected.min(visible_count - 1);

        let mut max_display_cols = 8usize;
        let mut formatted_rows = Vec::with_capacity(visible_count);
        let mut raw_items = Vec::with_capacity(visible_count);
        for (idx, item) in items.iter().take(visible_count).enumerate() {
            let row = format!("{}. {}", idx + 1, item);
            let cols = display_width_units(item);
            if cols > max_display_cols {
                max_display_cols = cols;
            }
            formatted_rows.push(row);
            raw_items.push(item.clone());
        }

        let logical_text_px = (max_display_cols as i32) * 10 + 44;
        let logical_width = (logical_text_px + POPUP_PADDING_X_PX * 2)
            .clamp(POPUP_MIN_WIDTH_PX, POPUP_MAX_WIDTH_PX);
        let width = scale_px(logical_width, eff_dpi);

        let mode_bar_h = scale_px(POPUP_MODE_BAR_HEIGHT_PX, eff_dpi);
        let row_h = scale_px(POPUP_ROW_HEIGHT_PX, eff_dpi);
        let pad_y = scale_px(POPUP_PADDING_Y_PX, eff_dpi);
        let footer_h = scale_px(POPUP_FOOTER_HEIGHT_PX, eff_dpi);
        let height = mode_bar_h + (visible_count as i32) * row_h + pad_y * 2 + footer_h;

        let (x, y, flipped_above_caret) = clamp_popup_rect(caret_rect, work_area, width, height);

        Some(Self {
            x,
            y,
            width,
            height,
            selected: clamped_selected,
            formatted_rows,
            raw_items,
            total_items: items.len(),
            dpi: eff_dpi,
            active_mode: ForcedModeBadge::Auto,
            compact_mode_only: false,
            flipped_above_caret,
        })
    }

    /// Computes a compact single-row Forced-Mode Pill HUD (`[漢字] [かな] [カナ] [半ｶﾅ] [全英] [半英]`)
    /// displayed below the caret when `F6`..`F10` forced conversion is active during live composition.
    pub fn compute_mode_strip_with_dpi(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        active_mode: ForcedModeBadge,
        dpi: u32,
    ) -> Self {
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let width = scale_px(POPUP_MIN_WIDTH_PX, eff_dpi);
        let height = scale_px(POPUP_COMPACT_HUD_HEIGHT_PX, eff_dpi);
        let (x, y, flipped_above_caret) = clamp_popup_rect(caret_rect, work_area, width, height);

        Self {
            x,
            y,
            width,
            height,
            selected: 0,
            formatted_rows: Vec::new(),
            raw_items: Vec::new(),
            total_items: 0,
            dpi: eff_dpi,
            active_mode,
            compact_mode_only: true,
            flipped_above_caret,
        }
    }

    pub const fn with_active_mode(mut self, mode: ForcedModeBadge) -> Self {
        self.active_mode = mode;
        self
    }
}

fn display_width_units(s: &str) -> usize {
    s.chars()
        .map(|c| if (c as u32) <= 0x7F { 1 } else { 2 })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_popup_layout_scales_dimensions_with_dpi_and_tracks_total_items() {
        let work = ScreenRect::new(0, 0, 3840, 2100);
        let caret = ScreenRect::new(500, 400, 504, 436);
        let items: Vec<String> = (1..=12).map(|i| format!("候補{i}")).collect();

        let base = CandidatePopupLayout::compute(caret, work, &items, 2)
            .expect("96 dpi")
            .with_active_mode(ForcedModeBadge::Hiragana);
        let hi =
            CandidatePopupLayout::compute_with_dpi(caret, work, &items, 2, 144).expect("144 dpi");
        let strip = CandidatePopupLayout::compute_mode_strip_with_dpi(
            caret,
            work,
            ForcedModeBadge::Hiragana,
            144,
        );

        assert_eq!(base.raw_items.len(), MAX_VISIBLE_CANDIDATES);
        assert_eq!(base.total_items, 12);
        assert_eq!(base.active_mode, ForcedModeBadge::Hiragana);
        assert!(!base.compact_mode_only);
        assert_eq!(base.raw_items[0], "候補1");
        assert_eq!(base.formatted_rows[0], "1. 候補1");
        assert_eq!(hi.y, caret.bottom + POPUP_CARET_GAP_PX);
        assert!(hi.width > base.width);
        assert!(hi.height > base.height);
        assert!(strip.compact_mode_only);
        assert_eq!(strip.active_mode, ForcedModeBadge::Hiragana);
        assert!(strip.height < hi.height);
    }
}
