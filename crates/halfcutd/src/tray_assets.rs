#![forbid(unsafe_code)]

//! Platform-independent system tray status formatting, safe UTF-16 fixed-buffer encoding,
//! and 4x4-supersampled 32-bpp BGRA + WORD-aligned 1-bpp AND-mask Halfcut tray icon rasterizer.

use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrayStatusSummary {
    pub version: String,
    pub preset: String,
    pub model_path: String,
    pub endpoint: String,
    pub committed_clauses: u64,
    pub zbt_updates: u64,
    pub state_bytes: u64,
    pub live_conversion: bool,
    pub auto_jpen: bool,
    pub incognito_mode: bool,
    pub forced_input_mode: halfcut_ipc::ForcedInputMode,
    pub user_lexicon_entries: usize,
    pub user_data_dir: Option<PathBuf>,
}

impl TrayStatusSummary {
    /// Formats the hover tooltip for `NOTIFYICONDATAW::szTip` (max 127 UTF-16 code units).
    pub fn tooltip_text(&self) -> String {
        let mode_tag = match self.forced_input_mode {
            halfcut_ipc::ForcedInputMode::Hiragana => "強制かな固定",
            halfcut_ipc::ForcedInputMode::Katakana => "強制カナ固定",
            halfcut_ipc::ForcedInputMode::HalfKatakana => "半角ｶﾅ固定",
            halfcut_ipc::ForcedInputMode::Auto => match (self.live_conversion, self.auto_jpen) {
                (true, true) => "ライブ変換+自動日英",
                (true, false) => "ライブ変換",
                (false, true) => "手動変換+自動日英",
                (false, false) => "手動変換",
            },
        };
        let secret_tag = if self.incognito_mode {
            "・シークレット"
        } else {
            ""
        };
        format!(
            "Halfcut Japanese IME v{} [{}{}]\n{}\n確定: {} / ZBT: {}",
            self.version, mode_tag, secret_tag, self.preset, self.committed_clauses, self.zbt_updates
        )
    }

    /// Formats the status header row shown at the top of the right-click tray popup menu.
    pub fn menu_model_line(&self) -> String {
        let state_mib = (self.state_bytes as f64) / (1024.0 * 1024.0);
        format!(
            "状態: {} ({:.2} MiB / 確定 {} / ZBT {})",
            self.preset, state_mib, self.committed_clauses, self.zbt_updates
        )
    }
}

/// Encodes `s` into a NUL-terminated fixed-size UTF-16 buffer `[u16; N]` without ever
/// splitting a surrogate pair across the truncation boundary.
pub fn encode_utf16_fixed<const N: usize>(s: &str) -> [u16; N] {
    let mut out = [0u16; N];
    if N <= 1 {
        return out;
    }
    let cap = N - 1;
    let mut pos = 0usize;
    let mut tmp = [0u16; 2];
    for ch in s.chars() {
        let encoded = ch.encode_utf16(&mut tmp);
        if pos + encoded.len() > cap {
            break;
        }
        out[pos..pos + encoded.len()].copy_from_slice(encoded);
        pos += encoded.len();
    }
    out
}

/// Computes the Win32 `CreateBitmap` 16-bit WORD-aligned scanline stride in bytes for a 1-bpp mask.
#[inline]
pub const fn mask_row_stride_bytes(size: usize) -> usize {
    size.div_ceil(16) * 2
}

/// Renders a crisp 4x4-supersampled 32-bpp top-down premultiplied BGRA icon and its
/// WORD-aligned 1-bpp Win32 `AND` mask for a given square pixel size (`16..=64`).
pub fn render_halfcut_icon_bgra(size: usize) -> (Vec<u8>, Vec<u8>) {
    let dim = size.clamp(16, 64);
    let mut bgra = vec![0u8; dim * dim * 4];
    let mask_stride = mask_row_stride_bytes(dim);
    let mut and_mask = vec![0u8; mask_stride * dim];

    let fdim = dim as f32;
    for py in 0..dim {
        for px in 0..dim {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;

            // 4x4 subpixel supersampling in normalized [0.0, 1.0]^2 icon coordinates
            for sy in 0..4 {
                let ny = ((py as f32) + ((sy as f32) + 0.5) * 0.25) / fdim;
                for sx in 0..4 {
                    let nx = ((px as f32) + ((sx as f32) + 0.5) * 0.25) / fdim;
                    let (r, g, b, a) = sample_halfcut_badge(nx, ny);
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }

            // Premultiplied BGRA output prevents light/dark fringe halos on Windows 10/11 taskbars.
            let inv = 1.0 / 16.0;
            let pm_r = (acc_r * inv * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            let pm_g = (acc_g * inv * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            let pm_b = (acc_b * inv * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
            let alpha = (acc_a * inv * 255.0 + 0.5).clamp(0.0, 255.0) as u8;

            let off = (py * dim + px) * 4;
            bgra[off] = pm_b;
            bgra[off + 1] = pm_g;
            bgra[off + 2] = pm_r;
            bgra[off + 3] = alpha;

            if alpha == 0 {
                let byte_idx = py * mask_stride + (px >> 3);
                let bit = 7 - (px & 7);
                and_mask[byte_idx] |= 1u8 << bit;
            }
        }
    }

    (bgra, and_mask)
}

fn sample_halfcut_badge(nx: f32, ny: f32) -> (f32, f32, f32, f32) {
    // Rounded-square SDF centered at (0.5, 0.5), half-extent 0.44, corner radius 0.20
    let dx = (nx - 0.5).abs() - (0.44 - 0.20);
    let dy = (ny - 0.5).abs() - (0.44 - 0.20);
    let qx = dx.max(0.0);
    let qy = dy.max(0.0);
    let outside = (qx * qx + qy * qy).sqrt() + dx.max(dy).min(0.0) - 0.20;
    if outside > 0.0 {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Vertical indigo-royal gradient (#2563EB -> #1E3A8A)
    let t = ny.clamp(0.0, 1.0);
    let mut r = 0.145 * (1.0 - t) + 0.118 * t;
    let mut g = 0.388 * (1.0 - t) + 0.227 * t;
    let mut b = 0.922 * (1.0 - t) + 0.541 * t;

    // Subtle inner rim highlight
    if outside > -0.045 {
        r = (r + 0.16).min(1.0);
        g = (g + 0.20).min(1.0);
        b = (b + 0.18).min(1.0);
    }

    // Bold geometric 'H' monogram with a Halfcut diagonal cyan slash accent:
    // Left stem: x in [0.25, 0.38], y in [0.23, 0.77]
    // Right stem: x in [0.62, 0.75], y in [0.23, 0.77]
    // Crossbar: x in [0.36, 0.64], y in [0.44, 0.56]
    let in_y = (0.23..=0.77).contains(&ny);
    let in_left = in_y && (0.25..=0.38).contains(&nx);
    let in_right = in_y && (0.62..=0.75).contains(&nx);
    let in_bar = (0.36..=0.64).contains(&nx) && (0.44..=0.56).contains(&ny);

    // Signature "half-cut" diagonal accent bar in bright sky-cyan (#38BDF8) on top-right corner
    let diag = (nx - 0.68) + (ny - 0.24);
    let in_accent = (0.58..=0.80).contains(&nx) && (0.18..=0.32).contains(&ny) && diag.abs() < 0.06;

    if in_left || in_right || in_bar {
        // Pure crisp white glyph
        r = 0.98;
        g = 0.99;
        b = 1.00;
    } else if in_accent {
        r = 0.220;
        g = 0.741;
        b = 0.973;
    }

    (r, g, b, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_fixed_encoding_never_splits_surrogate_pairs_and_nul_terminates() {
        // '𝄞' (U+1D11E) requires 2 UTF-16 code units (surrogate pair).
        let buf: [u16; 6] = encode_utf16_fixed("あ𝄞い");
        // Capacity is 5 code units ('あ'=1, '𝄞'=2, 'い'=1 -> total 4 <= 5)
        assert_eq!(buf[5], 0);
        let len = buf.iter().position(|&c| c == 0).unwrap();
        assert_eq!(String::from_utf16(&buf[..len]).unwrap(), "あ𝄞い");

        // Boundary case: buffer size 4 -> max 3 code units. "あい𝄞" needs 1 + 1 + 2 = 4 > 3,
        // so '𝄞' must be cleanly omitted rather than writing an unpaired high surrogate!
        let tight: [u16; 4] = encode_utf16_fixed("あい𝄞");
        assert_eq!(tight[3], 0);
        let tight_len = tight.iter().position(|&c| c == 0).unwrap();
        assert_eq!(tight_len, 2);
        assert_eq!(String::from_utf16(&tight[..tight_len]).unwrap(), "あい");
    }

    #[test]
    fn icon_rasterizer_respects_word_aligned_mask_stride_and_renders_glyph() {
        for size in [16usize, 20, 24, 32] {
            let (bgra, mask) = render_halfcut_icon_bgra(size);
            assert_eq!(bgra.len(), size * size * 4);
            let stride = mask_row_stride_bytes(size);
            assert_eq!(
                stride % 2,
                0,
                "Win32 CreateBitmap requires WORD-aligned rows"
            );
            assert!(stride * 8 >= size);
            assert_eq!(mask.len(), stride * size);

            // Outer corner (0, 0) is transparent and has AND mask bit = 1
            assert_eq!(bgra[3], 0);
            assert_ne!(mask[0] & 0x80, 0);

            // Center pixel (size/2, size/2) lies inside the white 'H' crossbar
            let cx = size / 2;
            let cy = size / 2;
            let center_off = (cy * size + cx) * 4;
            assert_eq!(bgra[center_off + 3], 255);
            assert!(bgra[center_off] > 240);
            assert!(bgra[center_off + 1] > 240);
            assert!(bgra[center_off + 2] > 240);
        }
    }

    #[test]
    fn tray_status_summary_tooltip_fits_notifyicondata_limit() {
        let summary = TrayStatusSummary {
            version: "0.1.0".to_string(),
            preset: "mini-8m+mozc-lattice".to_string(),
            model_path: "C:\\Program Files\\halfcut\\models\\galois_03a_mini8m_i8.hcpt".to_string(),
            endpoint: "127.0.0.1:41919".to_string(),
            committed_clauses: 128,
            zbt_updates: 42,
            state_bytes: 2_459_686,
            live_conversion: true,
            auto_jpen: true,
            incognito_mode: false,
            forced_input_mode: halfcut_ipc::ForcedInputMode::Auto,
            user_lexicon_entries: 7,
            user_data_dir: None,
        };
        let tip = summary.tooltip_text();
        assert!(tip.encode_utf16().count() < 128);
        let encoded: [u16; 128] = encode_utf16_fixed(&tip);
        assert_eq!(encoded[127], 0);
        assert!(summary.menu_model_line().contains("mini-8m+mozc-lattice"));
    }
}
