#![forbid(unsafe_code)]

//! Platform-independent Windows 11 Fluent Design (`WinUI 3 Settings`) layout, color tokens,
//! DPI scaling, and interactive hit-testing model for `halfcutd`.

use halfcut_ipc::ForcedInputMode;

/// Standard Win32 100% logical DPI baseline.
pub const BASE_DPI: u32 = 96;

/// Default logical dimensions of the Windows 11 Fluent Settings window.
pub const SETTINGS_DEFAULT_WIDTH_PX: i32 = 880;
pub const SETTINGS_DEFAULT_HEIGHT_PX: i32 = 600;
pub const SETTINGS_MIN_WIDTH_PX: i32 = 740;
pub const SETTINGS_MIN_HEIGHT_PX: i32 = 480;

/// Scales a 96-DPI logical pixel dimension symmetrically to `dpi` with nearest-integer rounding.
#[inline]
pub const fn scale_px(px: i32, dpi: u32) -> i32 {
    if dpi == 0 || dpi == BASE_DPI || px == 0 {
        return px;
    }
    let d = dpi as i64;
    let base = BASE_DPI as i64;
    if px > 0 {
        (((px as i64) * d + (base / 2)) / base) as i32
    } else {
        -((((-px) as i64) * d + (base / 2)) / base) as i32
    }
}

/// Packs `(r, g, b)` into a Win32 `COLORREF` (`0x00BBGGRR`).
#[inline]
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Extracts `(r, g, b)` from a Win32 `COLORREF` (`0x00BBGGRR`).
#[inline]
pub const fn unpack_rgb(color: u32) -> (u8, u8, u8) {
    (
        (color & 0xFF) as u8,
        ((color >> 8) & 0xFF) as u8,
        ((color >> 16) & 0xFF) as u8,
    )
}

/// Axis-aligned integer rectangle in physical client coordinates (`[left, right) × [top, bottom)`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RectI32 {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI32 {
    #[inline]
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    #[inline]
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    #[inline]
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }

    #[inline]
    pub const fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    #[inline]
    pub const fn offset_y(&self, dy: i32) -> Self {
        Self {
            left: self.left,
            top: self.top + dy,
            right: self.right,
            bottom: self.bottom + dy,
        }
    }
}

/// Windows 11 WinUI 3 Fluent Design color tokens supporting both OS Light and Dark themes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FluentPalette {
    pub is_dark: bool,
    pub window_bg: u32,
    pub nav_bg: u32,
    pub nav_hover_fill: u32,
    pub nav_active_fill: u32,
    pub card_bg: u32,
    pub card_hover_bg: u32,
    pub card_border: u32,
    pub divider: u32,
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub accent_pressed: u32,
    pub on_accent_text: u32,
    pub ctrl_bg: u32,
    pub ctrl_hover_bg: u32,
    pub ctrl_pressed_bg: u32,
    pub ctrl_border: u32,
    pub segment_well_bg: u32,
    pub toggle_off_fill: u32,
    pub toggle_off_border: u32,
    pub toggle_off_knob: u32,
    pub keycap_bg: u32,
    pub keycap_border: u32,
    pub danger_bg: u32,
    pub danger_hover_bg: u32,
    pub danger_border: u32,
    pub danger_text: u32,
    pub status_ok_bg: u32,
    pub status_ok_border: u32,
    pub status_ok_text: u32,
    pub status_err_bg: u32,
    pub status_err_border: u32,
    pub status_err_text: u32,
    pub scrollbar_thumb: u32,
}

impl FluentPalette {
    /// Authentic Windows 11 Fluent Light (`AppsUseLightTheme = 1`) palette.
    pub const fn light() -> Self {
        Self {
            is_dark: false,
            window_bg: rgb(0xF3, 0xF3, 0xF3),
            nav_bg: rgb(0xF3, 0xF3, 0xF3),
            nav_hover_fill: rgb(0xEA, 0xEA, 0xEA),
            nav_active_fill: rgb(0xE5, 0xE5, 0xE5),
            card_bg: rgb(0xFB, 0xFB, 0xFB),
            card_hover_bg: rgb(0xF6, 0xF6, 0xF6),
            card_border: rgb(0xE5, 0xE5, 0xE5),
            divider: rgb(0xE8, 0xE8, 0xE8),
            text_primary: rgb(0x1A, 0x1A, 0x1A),
            text_secondary: rgb(0x5D, 0x5D, 0x5D),
            text_muted: rgb(0x86, 0x86, 0x86),
            accent: rgb(0x00, 0x5F, 0xB8),
            accent_hover: rgb(0x00, 0x67, 0xC0),
            accent_pressed: rgb(0x00, 0x52, 0x9E),
            on_accent_text: rgb(0xFF, 0xFF, 0xFF),
            ctrl_bg: rgb(0xFF, 0xFF, 0xFF),
            ctrl_hover_bg: rgb(0xF5, 0xF5, 0xF5),
            ctrl_pressed_bg: rgb(0xEB, 0xEB, 0xEB),
            ctrl_border: rgb(0xD6, 0xD6, 0xD6),
            segment_well_bg: rgb(0xEE, 0xEE, 0xEE),
            toggle_off_fill: rgb(0xF5, 0xF5, 0xF5),
            toggle_off_border: rgb(0x8A, 0x8A, 0x8A),
            toggle_off_knob: rgb(0x5D, 0x5D, 0x5D),
            keycap_bg: rgb(0xF2, 0xF2, 0xF2),
            keycap_border: rgb(0xD4, 0xD4, 0xD4),
            danger_bg: rgb(0xFD, 0xF3, 0xF4),
            danger_hover_bg: rgb(0xFC, 0xE4, 0xE6),
            danger_border: rgb(0xF1, 0xBB, 0xBC),
            danger_text: rgb(0xC4, 0x2B, 0x1C),
            status_ok_bg: rgb(0xDF, 0xF6, 0xDD),
            status_ok_border: rgb(0x9F, 0xD8, 0x9F),
            status_ok_text: rgb(0x0F, 0x7B, 0x0F),
            status_err_bg: rgb(0xFD, 0xE7, 0xE9),
            status_err_border: rgb(0xF1, 0xBB, 0xBC),
            status_err_text: rgb(0xC4, 0x2B, 0x1C),
            scrollbar_thumb: rgb(0xB8, 0xB8, 0xB8),
        }
    }

    /// Authentic Windows 11 Fluent Dark (`AppsUseLightTheme = 0`) palette.
    pub const fn dark() -> Self {
        Self {
            is_dark: true,
            window_bg: rgb(0x20, 0x20, 0x20),
            nav_bg: rgb(0x20, 0x20, 0x20),
            nav_hover_fill: rgb(0x2D, 0x2D, 0x2D),
            nav_active_fill: rgb(0x32, 0x32, 0x32),
            card_bg: rgb(0x2B, 0x2B, 0x2B),
            card_hover_bg: rgb(0x30, 0x30, 0x30),
            card_border: rgb(0x3A, 0x3A, 0x3A),
            divider: rgb(0x37, 0x37, 0x37),
            text_primary: rgb(0xFF, 0xFF, 0xFF),
            text_secondary: rgb(0xC5, 0xC5, 0xC5),
            text_muted: rgb(0x9A, 0x9A, 0x9A),
            accent: rgb(0x4C, 0xC2, 0xFF),
            accent_hover: rgb(0x60, 0xCD, 0xFF),
            accent_pressed: rgb(0x38, 0xB0, 0xEE),
            on_accent_text: rgb(0x00, 0x00, 0x00),
            ctrl_bg: rgb(0x37, 0x37, 0x37),
            ctrl_hover_bg: rgb(0x40, 0x40, 0x40),
            ctrl_pressed_bg: rgb(0x2F, 0x2F, 0x2F),
            ctrl_border: rgb(0x4A, 0x4A, 0x4A),
            segment_well_bg: rgb(0x1F, 0x1F, 0x1F),
            toggle_off_fill: rgb(0x25, 0x25, 0x25),
            toggle_off_border: rgb(0x9A, 0x9A, 0x9A),
            toggle_off_knob: rgb(0xCF, 0xCF, 0xCF),
            keycap_bg: rgb(0x22, 0x22, 0x22),
            keycap_border: rgb(0x48, 0x48, 0x48),
            danger_bg: rgb(0x3A, 0x23, 0x25),
            danger_hover_bg: rgb(0x4A, 0x2B, 0x2E),
            danger_border: rgb(0x6E, 0x38, 0x3B),
            danger_text: rgb(0xFF, 0x99, 0xA4),
            status_ok_bg: rgb(0x1E, 0x35, 0x22),
            status_ok_border: rgb(0x2F, 0x59, 0x36),
            status_ok_text: rgb(0x6C, 0xCB, 0x5F),
            status_err_bg: rgb(0x3E, 0x22, 0x25),
            status_err_border: rgb(0x6E, 0x38, 0x3B),
            status_err_text: rgb(0xFF, 0x99, 0xA4),
            scrollbar_thumb: rgb(0x5A, 0x5A, 0x5A),
        }
    }
}

/// Top-level navigation sections in the Windows 11 Settings left rail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsPage {
    Input,
    Learning,
    Shortcuts,
    System,
}

impl SettingsPage {
    pub const ALL: [Self; 4] = [Self::Input, Self::Learning, Self::Shortcuts, Self::System];

    #[inline]
    pub const fn index(self) -> usize {
        match self {
            Self::Input => 0,
            Self::Learning => 1,
            Self::Shortcuts => 2,
            Self::System => 3,
        }
    }

    #[inline]
    pub const fn from_index(idx: usize) -> Self {
        match idx % 4 {
            0 => Self::Input,
            1 => Self::Learning,
            2 => Self::Shortcuts,
            _ => Self::System,
        }
    }

    pub const fn nav_label(self) -> &'static str {
        match self {
            Self::Input => "入力と変換",
            Self::Learning => "学習と辞書",
            Self::Shortcuts => "ショートカット",
            Self::System => "システム",
        }
    }

    /// Official Windows 11 `Segoe Fluent Icons` / `Segoe MDL2 Assets` glyph.
    pub const fn fluent_icon(self) -> &'static str {
        match self {
            Self::Input => "\u{E765}",     // KeyboardStandard
            Self::Learning => "\u{E82D}",  // Dictionary
            Self::Shortcuts => "\u{E92E}", // KeyboardShortcut
            Self::System => "\u{E713}",    // Settings
        }
    }

    /// Universal CJK/symbol glyph fallback if `Segoe Fluent Icons` is unavailable.
    pub const fn fallback_icon(self) -> &'static str {
        match self {
            Self::Input => "あ",
            Self::Learning => "辞",
            Self::Shortcuts => "鍵",
            Self::System => "設",
        }
    }

    pub const fn page_title(self) -> &'static str {
        match self {
            Self::Input => "入力と変換",
            Self::Learning => "学習とユーザー辞書",
            Self::Shortcuts => "キーボードショートカット",
            Self::System => "モデルとシステム",
        }
    }

    pub const fn page_subtitle(self) -> &'static str {
        match self {
            Self::Input => "リアルタイム漢字変換、モードレス日英認識、既定の入力文字種を設定します",
            Self::Learning => "Galois-03a の個人適応学習（ZBT）とユーザー学習辞書を管理します",
            Self::Shortcuts => {
                "変換中に使用できる文字種変換・1ストローク確定・インライン訂正操作の一覧です"
            }
            Self::System => {
                "推論モデル・辞書の稼働ステータス確認、ホットリロード、常駐の終了を行います"
            }
        }
    }
}

/// Interactive UI commands dispatched by clicking controls inside the Settings window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    SelectPage(SettingsPage),
    ToggleLiveConversion,
    ToggleAutoJpEn,
    SetForcedMode(ForcedInputMode),
    ResetSession,
    SaveZbtDelta,
    ReloadUserLexicon,
    OpenDataFolder,
    OpenUserLexicon,
    ReloadModel,
    ExitDaemon,
    DismissBanner,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonRole {
    Primary,
    Secondary,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ButtonVisual {
    pub rect: RectI32,
    pub label: &'static str,
    pub role: ButtonRole,
    pub action: SettingsAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegmentVisual {
    pub rect: RectI32,
    pub label: &'static str,
    pub mode: ForcedInputMode,
    pub action: SettingsAction,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleId {
    LiveConversion,
    AutoJpEn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CardBody {
    Toggle {
        id: ToggleId,
        track_rect: RectI32,
        label_rect: RectI32,
        action: SettingsAction,
    },
    ModeSegments {
        well_rect: RectI32,
        segments: [SegmentVisual; 4],
    },
    Buttons {
        buttons: Vec<ButtonVisual>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsCardVisual {
    pub rect: RectI32,
    pub fluent_icon: &'static str,
    pub fallback_icon: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub body: CardBody,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SectionHeadingVisual {
    pub rect: RectI32,
    pub title: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MetricTileVisual {
    pub rect: RectI32,
    pub label: &'static str,
    pub kind: MetricKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MetricKind {
    CommittedClauses,
    ZbtUpdates,
    UserLexiconEntries,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutRowVisual {
    pub rect: RectI32,
    pub title: &'static str,
    pub description: &'static str,
    pub keys: &'static [&'static str],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NavItemVisual {
    pub page: SettingsPage,
    pub rect: RectI32,
    pub indicator_rect: RectI32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HitRegion {
    pub rect: RectI32,
    pub action: SettingsAction,
}

/// Complete DPI-scaled geometry and hit-test map for a single frame of the Fluent Settings window.
#[derive(Clone, Debug)]
pub struct SettingsLayout {
    pub dpi: u32,
    pub client_w: i32,
    pub client_h: i32,
    pub nav_rect: RectI32,
    pub brand_icon_rect: RectI32,
    pub brand_title_rect: RectI32,
    pub brand_sub_rect: RectI32,
    pub nav_items: [NavItemVisual; 4],
    pub nav_status_rect: RectI32,
    pub header_title_rect: RectI32,
    pub header_sub_rect: RectI32,
    pub banner_rect: Option<RectI32>,
    pub banner_close_rect: Option<RectI32>,
    pub viewport_rect: RectI32,
    pub scroll_y: i32,
    pub max_scroll_y: i32,
    pub scrollbar_thumb_rect: Option<RectI32>,
    pub headings: Vec<SectionHeadingVisual>,
    pub metric_tiles: Vec<MetricTileVisual>,
    pub cards: Vec<SettingsCardVisual>,
    pub shortcut_rows: Vec<ShortcutRowVisual>,
    pub system_info_card_rect: Option<RectI32>,
    pub hit_regions: Vec<HitRegion>,
}

const SHORTCUT_SPECS: [(&str, &str, &[&str]); 6] = [
    (
        "ひらがな変換",
        "Shift 併用で1ストローク即時確定（大文字入力・末尾 n も自動解決）",
        &["F6", "Ctrl+U", "Shift+F6"],
    ),
    (
        "全角カタカナ変換",
        "Shift 併用で1ストローク即時確定（Shift + カタカナひらがなキー対応）",
        &["F7", "Ctrl+I", "Shift+F7"],
    ),
    (
        "半角ｶﾀｶﾅ変換",
        "濁点・半濁点・長音・句読点を含む半角ｶﾀｶﾅへ変換（Shift で即確定）",
        &["F8", "Ctrl+O", "Shift+F8"],
    ),
    (
        "全角英数変換",
        "押すごとに そのまま → 小文字 → 大文字 → 先頭大文字 を巡回",
        &["F9", "Ctrl+P", "Shift+F9"],
    ),
    (
        "半角英数変換",
        "押すごとに大文字・小文字を巡回（F11 / Shift+F10 で1ストローク確定）",
        &["F10", "F11", "Shift+F10"],
    ),
    (
        "インライン訂正＆即時学習",
        "変換中に正しい表記を入力して確定と同時にユーザー辞書＋ZBTへ即時学習",
        &["Ctrl × 2回"],
    ),
];

impl SettingsLayout {
    pub fn compute(
        client_w: i32,
        client_h: i32,
        dpi: u32,
        page: SettingsPage,
        requested_scroll_y: i32,
        has_banner: bool,
    ) -> Self {
        let dpi = if dpi == 0 {
            BASE_DPI
        } else {
            dpi.clamp(72, 480)
        };
        let s = |px: i32| scale_px(px, dpi);
        let cw = client_w.max(s(360));
        let ch = client_h.max(s(260));

        // 1. Left Navigation Rail (236 logical px)
        let nav_w = s(236);
        let nav_rect = RectI32::new(0, 0, nav_w, ch);
        let pad_nav = s(12);

        let brand_icon_size = s(36);
        let brand_icon_x = pad_nav + s(8);
        let brand_icon_y = s(18);
        let brand_icon_rect = RectI32::new(
            brand_icon_x,
            brand_icon_y,
            brand_icon_x + brand_icon_size,
            brand_icon_y + brand_icon_size,
        );
        let brand_text_x = brand_icon_rect.right + s(12);
        let brand_title_rect = RectI32::new(
            brand_text_x,
            brand_icon_y - s(1),
            nav_w - pad_nav,
            brand_icon_y + s(20),
        );
        let brand_sub_rect = RectI32::new(
            brand_text_x,
            brand_icon_y + s(19),
            nav_w - pad_nav,
            brand_icon_y + s(37),
        );

        let mut hit_regions = Vec::with_capacity(20);
        let nav_item_h = s(40);
        let nav_gap = s(4);
        let nav_start_y = s(74);
        let ind_w = s(3).max(2);
        let ind_h = s(18);

        let nav_items = std::array::from_fn(|idx| {
            let p = SettingsPage::from_index(idx);
            let top = nav_start_y + (idx as i32) * (nav_item_h + nav_gap);
            let rect = RectI32::new(pad_nav, top, nav_w - pad_nav, top + nav_item_h);
            let ind_top = top + (nav_item_h - ind_h) / 2;
            let indicator_rect =
                RectI32::new(rect.left, ind_top, rect.left + ind_w, ind_top + ind_h);
            hit_regions.push(HitRegion {
                rect,
                action: SettingsAction::SelectPage(p),
            });
            NavItemVisual {
                page: p,
                rect,
                indicator_rect,
            }
        });

        let status_h = s(58);
        let nav_status_rect = RectI32::new(
            pad_nav,
            (ch - status_h - s(14)).max(nav_start_y + 4 * (nav_item_h + nav_gap) + s(8)),
            nav_w - pad_nav,
            ch - s(14),
        );

        // 2. Right Content Area (max content column width 720 logical px, centered/left-aligned cleanly)
        let content_pad_x = s(32);
        let content_left = nav_w + content_pad_x;
        let avail_w = (cw - content_left - content_pad_x).max(s(320));
        let col_w = avail_w.min(s(720));
        let content_right = content_left + col_w;

        let header_title_rect = RectI32::new(content_left, s(18), content_right, s(52));
        let header_sub_rect = RectI32::new(content_left, s(52), content_right, s(74));

        let mut viewport_top = s(84);
        let (banner_rect, banner_close_rect) = if has_banner {
            let b_rect = RectI32::new(
                content_left,
                viewport_top,
                content_right,
                viewport_top + s(40),
            );
            let close_sz = s(26);
            let close_top = b_rect.top + (b_rect.height() - close_sz) / 2;
            let c_rect = RectI32::new(
                b_rect.right - close_sz - s(8),
                close_top,
                b_rect.right - s(8),
                close_top + close_sz,
            );
            hit_regions.push(HitRegion {
                rect: c_rect,
                action: SettingsAction::DismissBanner,
            });
            viewport_top = b_rect.bottom + s(10);
            (Some(b_rect), Some(c_rect))
        } else {
            (None, None)
        };

        let viewport_bottom = (ch - s(16)).max(viewport_top + s(80));
        let viewport_rect =
            RectI32::new(content_left, viewport_top, content_right, viewport_bottom);

        // Build un-scrolled page items starting at y = viewport_top
        let mut cursor_y = viewport_top;
        let mut headings = Vec::new();
        let mut metric_tiles = Vec::new();
        let mut cards = Vec::new();
        let mut shortcut_rows = Vec::new();
        let mut system_info_card_rect = None;

        let card_gap = s(6);
        let section_gap = s(18);
        let heading_h = s(22);

        match page {
            SettingsPage::Input => {
                headings.push(SectionHeadingVisual {
                    rect: RectI32::new(content_left, cursor_y, content_right, cursor_y + heading_h),
                    title: "変換動作",
                });
                cursor_y += heading_h + s(4);

                cards.push(Self::build_toggle_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E8C8}",
                    "漢",
                    "ライブ漢字変換",
                    "スペースキーを押さずに入力と同時に文脈から漢字へリアルタイム変換します",
                    ToggleId::LiveConversion,
                    SettingsAction::ToggleLiveConversion,
                ));
                cursor_y += s(68) + card_gap;

                cards.push(Self::build_toggle_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E8D2}",
                    "英",
                    "自動日英認識（モードレス英語）",
                    "半角/全角を切り替えずに英単語・コマンド・ファイルパスを自動判別します",
                    ToggleId::AutoJpEn,
                    SettingsAction::ToggleAutoJpEn,
                ));
                cursor_y += s(68) + section_gap;

                headings.push(SectionHeadingVisual {
                    rect: RectI32::new(content_left, cursor_y, content_right, cursor_y + heading_h),
                    title: "文字種とセッション",
                });
                cursor_y += heading_h + s(4);

                let mode_card_h = s(108);
                let mode_card_rect = RectI32::new(
                    content_left,
                    cursor_y,
                    content_right,
                    cursor_y + mode_card_h,
                );
                let well_pad = s(16);
                let well_rect = RectI32::new(
                    content_left + well_pad,
                    cursor_y + s(60),
                    content_right - well_pad,
                    cursor_y + s(96),
                );
                let inner_pad = s(3);
                let seg_gap = s(4);
                let total_seg_w = (well_rect.width() - inner_pad * 2 - seg_gap * 3).max(s(120));
                let seg_w = total_seg_w / 4;
                let specs: [(ForcedInputMode, &'static str); 4] = [
                    (ForcedInputMode::Auto, "自動変換（漢字）"),
                    (ForcedInputMode::Hiragana, "ひらがな固定"),
                    (ForcedInputMode::Katakana, "カタカナ固定"),
                    (ForcedInputMode::HalfKatakana, "半角ｶﾀｶﾅ固定"),
                ];
                let segments = std::array::from_fn(|i| {
                    let (mode, label) = specs[i];
                    let sx = well_rect.left + inner_pad + (i as i32) * (seg_w + seg_gap);
                    let sr = if i == 3 {
                        well_rect.right - inner_pad
                    } else {
                        sx + seg_w
                    };
                    SegmentVisual {
                        rect: RectI32::new(
                            sx,
                            well_rect.top + inner_pad,
                            sr,
                            well_rect.bottom - inner_pad,
                        ),
                        label,
                        mode,
                        action: SettingsAction::SetForcedMode(mode),
                    }
                });
                cards.push(SettingsCardVisual {
                    rect: mode_card_rect,
                    fluent_icon: "\u{E97E}",
                    fallback_icon: "字",
                    title: "既定の入力文字種",
                    subtitle: "通常入力時の文字種を固定します（変換中の F6〜F10 で一時上書き可能）",
                    body: CardBody::ModeSegments {
                        well_rect,
                        segments,
                    },
                });
                cursor_y += mode_card_h + card_gap;

                cards.push(Self::build_button_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E72C}",
                    "戻",
                    "変換セッション文脈をリセット",
                    "直前の入力文脈キャッシュのみ初期化します（学習辞書と ZBT は保持されます）",
                    &[(
                        "リセット",
                        96,
                        ButtonRole::Secondary,
                        SettingsAction::ResetSession,
                    )],
                ));
                cursor_y += s(68);
            }
            SettingsPage::Learning => {
                let tile_gap = s(10);
                let tile_h = s(78);
                let tile_w = (col_w - tile_gap * 2) / 3;
                let specs = [
                    ("確定文節数", MetricKind::CommittedClauses),
                    ("ZBT 連続適応更新", MetricKind::ZbtUpdates),
                    ("ユーザー辞書登録語", MetricKind::UserLexiconEntries),
                ];
                for (i, (label, kind)) in specs.into_iter().enumerate() {
                    let tx = content_left + (i as i32) * (tile_w + tile_gap);
                    let tr = if i == 2 { content_right } else { tx + tile_w };
                    metric_tiles.push(MetricTileVisual {
                        rect: RectI32::new(tx, cursor_y, tr, cursor_y + tile_h),
                        label,
                        kind,
                    });
                }
                cursor_y += tile_h + section_gap;

                headings.push(SectionHeadingVisual {
                    rect: RectI32::new(content_left, cursor_y, content_right, cursor_y + heading_h),
                    title: "個人適応データ（ZBT）とユーザー辞書",
                });
                cursor_y += heading_h + s(4);

                cards.push(Self::build_button_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E74E}",
                    "保",
                    "ZBT 個人適応データを今すぐ保存",
                    "メモリ上の Galois-03a 適応重み差分を user_zbt.hczbt へ即時書き出します",
                    &[(
                        "今すぐ保存",
                        108,
                        ButtonRole::Primary,
                        SettingsAction::SaveZbtDelta,
                    )],
                ));
                cursor_y += s(68) + card_gap;

                cards.push(Self::build_button_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E82D}",
                    "辞",
                    "ユーザー学習辞書（user_lexicon.tsv）",
                    "Ctrl 2回押しで学習した読み・表記ペアの確認やエディタでの直接編集を行えます",
                    &[
                        (
                            "フォルダ",
                            88,
                            ButtonRole::Secondary,
                            SettingsAction::OpenDataFolder,
                        ),
                        (
                            "辞書を編集",
                            98,
                            ButtonRole::Secondary,
                            SettingsAction::OpenUserLexicon,
                        ),
                        (
                            "再読込",
                            76,
                            ButtonRole::Secondary,
                            SettingsAction::ReloadUserLexicon,
                        ),
                    ],
                ));
                cursor_y += s(68);
            }
            SettingsPage::Shortcuts => {
                headings.push(SectionHeadingVisual {
                    rect: RectI32::new(content_left, cursor_y, content_right, cursor_y + heading_h),
                    title: "変換中ショートカット（非変換時はすべてアプリへ透過）",
                });
                cursor_y += heading_h + s(4);

                let row_h = s(54);
                let row_gap = s(5);
                for (idx, (title, description, keys)) in SHORTCUT_SPECS.iter().enumerate() {
                    let top = cursor_y + (idx as i32) * (row_h + row_gap);
                    shortcut_rows.push(ShortcutRowVisual {
                        rect: RectI32::new(content_left, top, content_right, top + row_h),
                        title,
                        description,
                        keys,
                    });
                }
                cursor_y += (SHORTCUT_SPECS.len() as i32) * row_h
                    + ((SHORTCUT_SPECS.len() - 1) as i32) * row_gap;
            }
            SettingsPage::System => {
                headings.push(SectionHeadingVisual {
                    rect: RectI32::new(content_left, cursor_y, content_right, cursor_y + heading_h),
                    title: "推論エンジン・稼働情報",
                });
                cursor_y += heading_h + s(4);

                let info_h = s(144);
                system_info_card_rect = Some(RectI32::new(
                    content_left,
                    cursor_y,
                    content_right,
                    cursor_y + info_h,
                ));
                cursor_y += info_h + section_gap;

                headings.push(SectionHeadingVisual {
                    rect: RectI32::new(content_left, cursor_y, content_right, cursor_y + heading_h),
                    title: "メンテナンスと終了",
                });
                cursor_y += heading_h + s(4);

                cards.push(Self::build_button_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E72C}",
                    "読",
                    "モデル・システム辞書を再読み込み",
                    "アプリを再起動せずに .hcpt チェックポイントと辞書をライブホットリロードします",
                    &[(
                        "再読み込み",
                        108,
                        ButtonRole::Secondary,
                        SettingsAction::ReloadModel,
                    )],
                ));
                cursor_y += s(68) + card_gap;

                cards.push(Self::build_button_card(
                    content_left,
                    content_right,
                    cursor_y,
                    dpi,
                    "\u{E7E8}",
                    "終",
                    "Halfcut デーモンを終了",
                    "学習データを保存してからタスクトレイ常駐とバックグラウンド変換を停止します",
                    &[(
                        "Halfcut を終了",
                        124,
                        ButtonRole::Danger,
                        SettingsAction::ExitDaemon,
                    )],
                ));
                cursor_y += s(68);
            }
        }

        let content_h = (cursor_y - viewport_top + s(8)).max(0);
        let viewport_h = viewport_rect.height().max(1);
        let max_scroll_y = (content_h - viewport_h).max(0);
        let scroll_y = requested_scroll_y.clamp(0, max_scroll_y);

        // Apply `-scroll_y` vertical offset to all scrollable items and register visible hit regions
        if scroll_y != 0 {
            for h in &mut headings {
                h.rect = h.rect.offset_y(-scroll_y);
            }
            for m in &mut metric_tiles {
                m.rect = m.rect.offset_y(-scroll_y);
            }
            for sr in &mut shortcut_rows {
                sr.rect = sr.rect.offset_y(-scroll_y);
            }
            if let Some(ref mut r) = system_info_card_rect {
                *r = r.offset_y(-scroll_y);
            }
            for c in &mut cards {
                c.rect = c.rect.offset_y(-scroll_y);
                match &mut c.body {
                    CardBody::Toggle {
                        track_rect,
                        label_rect,
                        ..
                    } => {
                        *track_rect = track_rect.offset_y(-scroll_y);
                        *label_rect = label_rect.offset_y(-scroll_y);
                    }
                    CardBody::ModeSegments {
                        well_rect,
                        segments,
                    } => {
                        *well_rect = well_rect.offset_y(-scroll_y);
                        for seg in segments {
                            seg.rect = seg.rect.offset_y(-scroll_y);
                        }
                    }
                    CardBody::Buttons { buttons } => {
                        for b in buttons {
                            b.rect = b.rect.offset_y(-scroll_y);
                        }
                    }
                }
            }
        }

        for c in &cards {
            match &c.body {
                CardBody::Toggle { action, .. } => {
                    if let Some(clipped) = clip_to_viewport(c.rect, viewport_rect) {
                        hit_regions.push(HitRegion {
                            rect: clipped,
                            action: *action,
                        });
                    }
                }
                CardBody::ModeSegments { segments, .. } => {
                    for seg in segments {
                        if let Some(clipped) = clip_to_viewport(seg.rect, viewport_rect) {
                            hit_regions.push(HitRegion {
                                rect: clipped,
                                action: seg.action,
                            });
                        }
                    }
                }
                CardBody::Buttons { buttons } => {
                    for b in buttons {
                        if let Some(clipped) = clip_to_viewport(b.rect, viewport_rect) {
                            hit_regions.push(HitRegion {
                                rect: clipped,
                                action: b.action,
                            });
                        }
                    }
                }
            }
        }

        let scrollbar_thumb_rect = if max_scroll_y > 0 {
            let track_top = viewport_rect.top + s(2);
            let track_bottom = viewport_rect.bottom - s(2);
            let track_h = (track_bottom - track_top).max(s(24));
            let thumb_h = ((track_h as i64 * viewport_h as i64) / (content_h.max(1) as i64))
                .clamp(s(24) as i64, track_h as i64) as i32;
            let travel = (track_h - thumb_h).max(0);
            let thumb_top =
                track_top + ((travel as i64 * scroll_y as i64) / (max_scroll_y as i64)) as i32;
            let sb_x = (cw - s(10)).max(content_right + s(4));
            Some(RectI32::new(
                sb_x,
                thumb_top,
                sb_x + s(4).max(3),
                thumb_top + thumb_h,
            ))
        } else {
            None
        };

        Self {
            dpi,
            client_w: cw,
            client_h: ch,
            nav_rect,
            brand_icon_rect,
            brand_title_rect,
            brand_sub_rect,
            nav_items,
            nav_status_rect,
            header_title_rect,
            header_sub_rect,
            banner_rect,
            banner_close_rect,
            viewport_rect,
            scroll_y,
            max_scroll_y,
            scrollbar_thumb_rect,
            headings,
            metric_tiles,
            cards,
            shortcut_rows,
            system_info_card_rect,
            hit_regions,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_toggle_card(
        left: i32,
        right: i32,
        top: i32,
        dpi: u32,
        fluent_icon: &'static str,
        fallback_icon: &'static str,
        title: &'static str,
        subtitle: &'static str,
        id: ToggleId,
        action: SettingsAction,
    ) -> SettingsCardVisual {
        let s = |px: i32| scale_px(px, dpi);
        let h = s(68);
        let rect = RectI32::new(left, top, right, top + h);
        let track_w = s(40);
        let track_h = s(20);
        let track_right = right - s(18);
        let track_top = top + (h - track_h) / 2;
        let track_rect = RectI32::new(
            track_right - track_w,
            track_top,
            track_right,
            track_top + track_h,
        );
        let label_rect = RectI32::new(
            track_rect.left - s(48),
            track_top - s(2),
            track_rect.left - s(10),
            track_top + track_h + s(2),
        );
        SettingsCardVisual {
            rect,
            fluent_icon,
            fallback_icon,
            title,
            subtitle,
            body: CardBody::Toggle {
                id,
                track_rect,
                label_rect,
                action,
            },
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn build_button_card(
        left: i32,
        right: i32,
        top: i32,
        dpi: u32,
        fluent_icon: &'static str,
        fallback_icon: &'static str,
        title: &'static str,
        subtitle: &'static str,
        specs: &[(&'static str, i32, ButtonRole, SettingsAction)],
    ) -> SettingsCardVisual {
        let s = |px: i32| scale_px(px, dpi);
        let h = s(68);
        let rect = RectI32::new(left, top, right, top + h);
        let btn_h = s(32);
        let btn_top = top + (h - btn_h) / 2;
        let btn_gap = s(8);
        let mut cursor_right = right - s(16);
        let mut buttons = Vec::with_capacity(specs.len());
        for &(label, width_logical, role, action) in specs.iter().rev() {
            let bw = s(width_logical);
            let br = RectI32::new(cursor_right - bw, btn_top, cursor_right, btn_top + btn_h);
            buttons.push(ButtonVisual {
                rect: br,
                label,
                role,
                action,
            });
            cursor_right = br.left - btn_gap;
        }
        buttons.reverse();
        SettingsCardVisual {
            rect,
            fluent_icon,
            fallback_icon,
            title,
            subtitle,
            body: CardBody::Buttons { buttons },
        }
    }

    /// Returns the topmost interactive `SettingsAction` at physical client point `(x, y)`.
    pub fn hit_test(&self, x: i32, y: i32) -> Option<SettingsAction> {
        self.hit_regions
            .iter()
            .rev()
            .find(|hr| hr.rect.contains(x, y))
            .map(|hr| hr.action)
    }
}

fn clip_to_viewport(rect: RectI32, viewport: RectI32) -> Option<RectI32> {
    let top = rect.top.max(viewport.top);
    let bottom = rect.bottom.min(viewport.bottom);
    let left = rect.left.max(viewport.left);
    let right = rect.right.min(viewport.right);
    if right > left && bottom > top {
        Some(RectI32::new(left, top, right, bottom))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fluent_palettes_have_distinct_light_and_dark_contrast() {
        let light = FluentPalette::light();
        let dark = FluentPalette::dark();
        assert!(!light.is_dark);
        assert!(dark.is_dark);
        assert_ne!(light.window_bg, dark.window_bg);
        assert_ne!(light.card_bg, dark.card_bg);
        assert_ne!(light.text_primary, dark.text_primary);
    }

    #[test]
    fn layout_covers_all_pages_without_scroll_at_default_size_and_hit_tests_cleanly() {
        for page in SettingsPage::ALL {
            let layout = SettingsLayout::compute(
                SETTINGS_DEFAULT_WIDTH_PX,
                SETTINGS_DEFAULT_HEIGHT_PX,
                BASE_DPI,
                page,
                0,
                false,
            );
            assert_eq!(
                layout.max_scroll_y, 0,
                "page {page:?} should fit cleanly at 880x600 without scrolling"
            );

            // Every nav item must hit-test to its corresponding page
            for nav in &layout.nav_items {
                let cx = nav.rect.left + nav.rect.width() / 2;
                let cy = nav.rect.top + nav.rect.height() / 2;
                assert_eq!(
                    layout.hit_test(cx, cy),
                    Some(SettingsAction::SelectPage(nav.page))
                );
            }
        }

        // Input page controls hit-test cleanly at 150% High-DPI (144 DPI)
        let hi_dpi = SettingsLayout::compute(
            scale_px(SETTINGS_DEFAULT_WIDTH_PX, 144),
            scale_px(SETTINGS_DEFAULT_HEIGHT_PX, 144),
            144,
            SettingsPage::Input,
            0,
            true,
        );
        assert!(hi_dpi.banner_rect.is_some());
        let close_rc = hi_dpi.banner_close_rect.unwrap();
        assert_eq!(
            hi_dpi.hit_test(close_rc.left + 2, close_rc.top + 2),
            Some(SettingsAction::DismissBanner)
        );
        assert_eq!(hi_dpi.cards.len(), 4);
    }

    #[test]
    fn compact_height_enables_clamped_scrolling_and_scrollbar_thumb() {
        let layout = SettingsLayout::compute(740, 320, BASE_DPI, SettingsPage::Input, 9999, false);
        assert!(layout.max_scroll_y > 0);
        assert_eq!(layout.scroll_y, layout.max_scroll_y);
        assert!(layout.scrollbar_thumb_rect.is_some());
    }
}
