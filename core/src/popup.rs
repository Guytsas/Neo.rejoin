use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io;
use std::path::Path;

/// Raw RGBA8 decoded screenshot frame.
#[derive(Debug, Clone)]
pub struct RgbaImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbaImage {
    #[inline]
    pub fn rgb(&self, x: u32, y: u32) -> (u8, u8, u8) {
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        if idx + 2 >= self.pixels.len() {
            return (0, 0, 0);
        }
        (self.pixels[idx], self.pixels[idx + 1], self.pixels[idx + 2])
    }

    pub fn decode_png_file(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let decoder = png::Decoder::new(file);
        let mut reader = decoder
            .read_info()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let info = reader
            .next_frame(&mut buf)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let bytes = &buf[..info.buffer_size()];

        let pixel_count = (info.width as usize).saturating_mul(info.height as usize);
        let mut rgba = Vec::with_capacity(pixel_count.saturating_mul(4));

        match info.color_type {
            png::ColorType::Rgba => {
                rgba.extend_from_slice(bytes);
            }
            png::ColorType::Rgb => {
                for &[r, g, b] in bytes.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[r, g, b, 255]);
                }
            }
            png::ColorType::GrayscaleAlpha => {
                for &[g, a] in bytes.as_chunks::<2>().0 {
                    rgba.extend_from_slice(&[g, g, g, a]);
                }
            }
            png::ColorType::Grayscale => {
                for &g in bytes {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            png::ColorType::Indexed => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unsupported indexed PNG color type",
                ));
            }
        }

        Ok(Self {
            width: info.width,
            height: info.height,
            pixels: rgba,
        })
    }
}

/// Measured pixel ratios for one scanned region.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RegionScan {
    pub name: String,
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
    pub gray_pct: f64,
    pub white_pct: f64,
    pub center_gray_pct: f64,
    pub matched: bool,
}

/// Full popup scan result (used both in runtime detection and `diag` mode).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PopupScanResult {
    pub screen_w: u32,
    pub screen_h: u32,
    pub matched: bool,
    pub regions: Vec<RegionScan>,
}

/// Evaluates Roblox disconnect dialog signature on a rectangular region:
/// - dialog gray: |r - 57| <= 12 && |g - 59| <= 12 && |b - 61| <= 12 (>= 18% total, >= 25% center)
/// - dialog text/button white: r,g,b >= 235 (1%..25% total)
pub fn scan_region(
    img: &RgbaImage,
    name: &str,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> RegionScan {
    let l = left.max(0).min(img.width as i32) as u32;
    let t = top.max(0).min(img.height as i32) as u32;
    let r = right.max(0).min(img.width as i32) as u32;
    let b = bottom.max(0).min(img.height as i32) as u32;

    if r <= l || b <= t {
        return RegionScan {
            name: name.to_string(),
            left: l,
            top: t,
            right: r,
            bottom: b,
            gray_pct: 0.0,
            white_pct: 0.0,
            center_gray_pct: 0.0,
            matched: false,
        };
    }

    let win_w = r - l;
    let win_h = b - t;
    if win_w < 80 || win_h < 80 {
        return RegionScan {
            name: name.to_string(),
            left: l,
            top: t,
            right: r,
            bottom: b,
            gray_pct: 0.0,
            white_pct: 0.0,
            center_gray_pct: 0.0,
            matched: false,
        };
    }

    let c_left = l + win_w / 5;
    let c_right = r - win_w / 5;
    let c_top = t + win_h / 4;
    let c_bottom = b - win_h / 4;

    let mut total: u64 = 0;
    let mut gray: u64 = 0;
    let mut white: u64 = 0;
    let mut c_total: u64 = 0;
    let mut c_gray: u64 = 0;

    let mut y = t;
    while y < b {
        let in_cy = y >= c_top && y <= c_bottom;
        let mut x = l;
        while x < r {
            let (pr, pg, pb) = img.rgb(x, y);
            let is_gray = (pr as i32 - 57).abs() <= 12
                && (pg as i32 - 59).abs() <= 12
                && (pb as i32 - 61).abs() <= 12;
            let is_white = pr >= 235 && pg >= 235 && pb >= 235;
            total += 1;
            if is_gray {
                gray += 1;
            }
            if is_white {
                white += 1;
            }
            if in_cy && x >= c_left && x <= c_right {
                c_total += 1;
                if is_gray {
                    c_gray += 1;
                }
            }
            x += 4;
        }
        y += 4;
    }

    let matched = total > 0
        && gray * 100 >= total * 18
        && white * 100 >= total
        && white * 100 <= total * 25
        && (c_total == 0 || c_gray * 100 >= c_total * 25);

    let gray_pct = if total > 0 {
        (gray as f64) * 100.0 / (total as f64)
    } else {
        0.0
    };
    let white_pct = if total > 0 {
        (white as f64) * 100.0 / (total as f64)
    } else {
        0.0
    };
    let center_gray_pct = if c_total > 0 {
        (c_gray as f64) * 100.0 / (c_total as f64)
    } else {
        0.0
    };

    RegionScan {
        name: name.to_string(),
        left: l,
        top: t,
        right: r,
        bottom: b,
        gray_pct: (gray_pct * 10.0).round() / 10.0,
        white_pct: (white_pct * 10.0).round() / 10.0,
        center_gray_pct: (center_gray_pct * 10.0).round() / 10.0,
        matched,
    }
}

/// Checks a clone's reported bounds for a disconnect dialog.
/// If bounds cover >= 90% of the display and `total_clones >= 2`, also checks ONLY
/// this clone's own grid cell (plus top-half cell when `total == 2 && rows == 1`)
/// so one clone's dialog never causes a false positive on another clone.
pub fn detect_popup_for_clone(
    img: &RgbaImage,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    clone_index: usize,
    total_clones: usize,
) -> PopupScanResult {
    let w = img.width as i32;
    let h = img.height as i32;
    let mut regions = Vec::new();

    let primary = scan_region(img, "task_bounds", left, top, right, bottom);
    let mut matched = primary.matched;
    let rw = (primary.right as i64) - (primary.left as i64);
    let rh = (primary.bottom as i64) - (primary.top as i64);
    regions.push(primary);

    let is_fullscreen_fallback = rw * 10 >= (w as i64) * 9 && rh * 10 >= (h as i64) * 9;
    if !matched && is_fullscreen_fallback && total_clones >= 2 && clone_index < total_clones {
        let cols = ((total_clones as f64).sqrt().ceil() as usize).max(1);
        let rows = total_clones.div_ceil(cols).max(1);
        let cell_w = w / (cols as i32);
        let cell_h = h / (rows as i32);
        let cx = ((clone_index % cols) as i32) * cell_w;
        let cy = ((clone_index / cols) as i32) * cell_h;

        let cell_scan = scan_region(img, "grid_cell", cx, cy, cx + cell_w, cy + cell_h);
        if cell_scan.matched {
            matched = true;
        }
        regions.push(cell_scan);

        if !matched && total_clones == 2 && rows == 1 {
            let top_half = scan_region(img, "grid_top_half", cx, 0, cx + cell_w, h / 2);
            if top_half.matched {
                matched = true;
            }
            regions.push(top_half);
        }
    }

    PopupScanResult {
        screen_w: img.width,
        screen_h: img.height,
        matched,
        regions,
    }
}
