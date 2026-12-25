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

/// Returns `true` when a collapsed caret rectangle looks like a horizontal line bar
/// indicating vertical Japanese writing (`width > height * 1.5`).
pub const fn is_vertical_caret_rect(rc: ScreenRect) -> bool {
    let w = rc.width();
    let h = rc.height();
    w > 0 && h > 0 && (w as i64) * 2 > (h as i64) * 3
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
    /// Global 0-based selected candidate index across the full list (`0..total_items`).
    pub selected: usize,
    pub page_start: u32,
    pub page_size: u8,
    pub formatted_rows: Vec<String>,
    pub raw_items: Vec<String>,
    pub annotations: Vec<String>,
    pub total_items: usize,
    pub dpi: u32,
    pub active_mode: ForcedModeBadge,
    pub compact_mode_only: bool,
    pub is_prediction: bool,
    pub vertical: bool,
    pub flipped_above_caret: bool,
}

fn clamp_popup_rect(
    caret_rect: ScreenRect,
    work_area: ScreenRect,
    width: i32,
    height: i32,
    vertical: bool,
) -> (i32, i32, bool) {
    let valid_work = work_area.width() > 0 && work_area.height() > 0;
    let mut flipped_above_caret = false;

    let (mut x, mut y) = if vertical {
        // Vertical writing: place beside the caret column (left preferred, flip right if clipped).
        let mut vx = caret_rect.left - width - POPUP_CARET_GAP_PX;
        let vy = caret_rect.top;
        if valid_work && vx < work_area.left {
            vx = caret_rect.right + POPUP_CARET_GAP_PX;
        }
        (vx, vy)
    } else {
        (caret_rect.left, caret_rect.bottom + POPUP_CARET_GAP_PX)
    };

    if valid_work {
        if !vertical && y + height > work_area.bottom {
            let above_y = caret_rect.top - height - POPUP_CARET_GAP_PX;
            if above_y >= work_area.top {
                y = above_y;
                flipped_above_caret = true;
            } else {
                y = (work_area.bottom - height).max(work_area.top);
            }
        } else if y + height > work_area.bottom {
            y = (work_area.bottom - height).max(work_area.top);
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
    /// Computes deterministic 96-DPI popup placement relative to `caret_rect`, slicing the current
    /// page of up to 9 candidates containing the global 0-based `selected` index.
    pub fn compute(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
    ) -> Option<Self> {
        Self::compute_paged(
            caret_rect,
            work_area,
            items,
            &[],
            selected,
            BASE_DPI,
            MAX_VISIBLE_CANDIDATES as u8,
            false,
            false,
        )
    }

    /// Per-Monitor DPI-aware variant of [`Self::compute`].
    pub fn compute_with_dpi(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        selected: usize,
        dpi: u32,
    ) -> Option<Self> {
        Self::compute_paged(
            caret_rect,
            work_area,
            items,
            &[],
            selected,
            dpi,
            MAX_VISIBLE_CANDIDATES as u8,
            false,
            false,
        )
    }

    /// Full paged / annotated / prediction / vertical-writing candidate popup layout computation.
    #[allow(clippy::too_many_arguments)]
    pub fn compute_paged(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        items: &[String],
        annotations: &[String],
        selected: usize,
        dpi: u32,
        page_size: u8,
        is_prediction: bool,
        vertical: bool,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let eff_page_size = page_size.clamp(1, MAX_VISIBLE_CANDIDATES as u8);
        let page_cap = eff_page_size as usize;
        let clamped_selected = selected.min(items.len() - 1);
        let page_start = (clamped_selected / page_cap) * page_cap;
        let page_end = (page_start + page_cap).min(items.len());
        let visible_slice = &items[page_start..page_end];
        let visible_count = visible_slice.len();

        let mut max_display_cols = 8usize;
        let mut formatted_rows = Vec::with_capacity(visible_count);
        let mut raw_items = Vec::with_capacity(visible_count);
        let mut sliced_annotations = Vec::with_capacity(visible_count);
        for (idx, item) in visible_slice.iter().enumerate() {
            let row = format!("{}. {}", idx + 1, item);
            let mut cols = display_width_units(item);
            let ann = annotations
                .get(page_start + idx)
                .cloned()
                .unwrap_or_default();
            if !ann.is_empty() {
                cols += 2 + display_width_units(&ann);
            }
            if cols > max_display_cols {
                max_display_cols = cols;
            }
            formatted_rows.push(row);
            raw_items.push(item.clone());
            sliced_annotations.push(ann);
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

        let (x, y, flipped_above_caret) =
            clamp_popup_rect(caret_rect, work_area, width, height, vertical);

        Some(Self {
            x,
            y,
            width,
            height,
            selected: clamped_selected,
            page_start: page_start as u32,
            page_size: eff_page_size,
            formatted_rows,
            raw_items,
            annotations: sliced_annotations,
            total_items: items.len(),
            dpi: eff_dpi,
            active_mode: ForcedModeBadge::Auto,
            compact_mode_only: false,
            is_prediction,
            vertical,
            flipped_above_caret,
        })
    }

    /// Computes a compact single-row Forced-Mode Pill HUD displayed near the caret.
    pub fn compute_mode_strip_with_dpi(
        caret_rect: ScreenRect,
        work_area: ScreenRect,
        active_mode: ForcedModeBadge,
        dpi: u32,
    ) -> Self {
        let eff_dpi = if dpi == 0 { BASE_DPI } else { dpi };
        let width = scale_px(POPUP_MIN_WIDTH_PX, eff_dpi);
        let height = scale_px(POPUP_COMPACT_HUD_HEIGHT_PX, eff_dpi);
        let (x, y, flipped_above_caret) =
            clamp_popup_rect(caret_rect, work_area, width, height, false);

        Self {
            x,
            y,
            width,
            height,
            selected: 0,
            page_start: 0,
            page_size: MAX_VISIBLE_CANDIDATES as u8,
            formatted_rows: Vec::new(),
            raw_items: Vec::new(),
            annotations: Vec::new(),
            total_items: 0,
            dpi: eff_dpi,
            active_mode,
            compact_mode_only: true,
            is_prediction: false,
            vertical: false,
            flipped_above_caret,
        }
    }

    pub const fn with_active_mode(mut self, mode: ForcedModeBadge) -> Self {
        self.active_mode = mode;
        self
    }

    pub const fn with_vertical(mut self, vertical: bool) -> Self {
        self.vertical = vertical;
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
        assert_eq!(base.page_start, 0);
        assert_eq!(base.page_size, 9);
        assert_eq!(base.selected, 2);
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

    #[test]
    fn candidate_popup_paging_slices_second_page_and_annotations() {
        let work = ScreenRect::new(0, 0, 1920, 1080);
        let caret = ScreenRect::new(200, 200, 202, 224);
        let items: Vec<String> = (1..=12).map(|i| format!("語{i}")).collect();
        let anns: Vec<String> = (1..=12).map(|i| format!("[注{i}]")).collect();

        let page2 =
            CandidatePopupLayout::compute_paged(caret, work, &items, &anns, 10, 96, 9, true, false)
                .expect("page2");
        assert_eq!(page2.selected, 10);
        assert_eq!(page2.page_start, 9);
        assert_eq!(page2.page_size, 9);
        assert_eq!(page2.raw_items, vec!["語10", "語11", "語12"]);
        assert_eq!(page2.annotations, vec!["[注10]", "[注11]", "[注12]"]);
        assert_eq!(page2.formatted_rows[0], "1. 語10");
        assert!(page2.is_prediction);
        assert!(!page2.vertical);
    }

    #[test]
    fn vertical_caret_detection_and_side_placement() {
        assert!(is_vertical_caret_rect(ScreenRect::new(500, 200, 524, 204)));
        assert!(!is_vertical_caret_rect(ScreenRect::new(500, 200, 502, 224)));

        let work = ScreenRect::new(0, 0, 1920, 1080);
        let caret = ScreenRect::new(600, 200, 624, 204);
        let items = vec!["縦".to_owned(), "書".to_owned()];
        let lay =
            CandidatePopupLayout::compute_paged(caret, work, &items, &[], 0, 96, 9, false, true)
                .expect("vertical");
        assert!(lay.vertical);
        assert!(lay.x + lay.width <= caret.left);
        assert_eq!(lay.y, caret.top);
    }
}
