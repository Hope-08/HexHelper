use image::RgbaImage;

use crate::layout::LayoutConfig;

/// 标题文字亮度阈值：海克斯卡标题为浅色字，卡片底为深色半透明遮罩。
const BRIGHT_LUMA: u8 = 165;
const DARK_LUMA: u8 = 60;
/// 强信号：标题字占比足够高且背景足够暗。正常战斗画面的技能特效/血条也可能很亮，
/// 但通常缺少大片深色卡片底，必须同时满足亮/暗比例才放行。
const STRONG_BRIGHT_RATIO: f32 = 0.035;
const STRONG_DARK_RATIO: f32 = 0.72;
/// 弱信号：少量高亮字 + 大片深色底，兼容动画入场/半透明阶段。
const WEAK_BRIGHT_RATIO: f32 = 0.02;
const WEAK_DARK_RATIO: f32 = 0.85;
/// 卡片标题应位于槽位中部；计分板等深色表格的亮字/图标会顶到槽位上下边缘。
const EDGE_BRIGHT_RATIO_MAX: f32 = 0.02;

/// 廉价视觉门禁结果：用于在跑 OCR 之前快速判断三个槽位是否存在选卡界面。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandGate {
    pub passed: bool,
    pub active_slots: u8,
    pub bright_ratio: f32,
    pub dark_ratio: f32,
}

fn pixel_luma(pixel: &image::Rgba<u8>) -> u8 {
    ((pixel[0] as u16 * 30 + pixel[1] as u16 * 59 + pixel[2] as u16 * 11) / 100) as u8
}

/// 按布局槽位统计标题带内每个槽位的亮/暗占比与上下边缘亮像素占比，
/// 要求至少两个槽位同时呈现“深色卡片底 + 居中亮字”才放行。
pub fn slot_gate(
    band_image: &RgbaImage,
    layout: &LayoutConfig,
    origin_x: u32,
    origin_y: u32,
    frame_width: u32,
    frame_height: u32,
) -> BandGate {
    let band_w = band_image.width();
    let band_h = band_image.height();
    if band_w == 0 || band_h == 0 {
        return BandGate {
            passed: false,
            active_slots: 0,
            bright_ratio: 0.0,
            dark_ratio: 0.0,
        };
    }

    let mut active_slots = 0u8;
    let mut total_bright = 0u64;
    let mut total_dark = 0u64;
    let mut total_pixels = 0u64;
    for slot in &layout.slots {
        let rect = slot.to_pixel(frame_width, frame_height);
        let slot_x0 = rect.x.saturating_sub(origin_x);
        let slot_y0 = rect.y.saturating_sub(origin_y);
        let slot_x1 = rect
            .x
            .saturating_add(rect.width)
            .saturating_sub(origin_x)
            .min(band_w);
        let slot_y1 = rect
            .y
            .saturating_add(rect.height)
            .saturating_sub(origin_y)
            .min(band_h);
        if slot_x1 <= slot_x0 || slot_y1 <= slot_y0 {
            continue;
        }
        let slot_h = slot_y1 - slot_y0;
        let edge_h = (slot_h / 6).max(1);
        let mut bright = 0u64;
        let mut dark = 0u64;
        let mut edge_bright = 0u64;
        let mut edge_pixels = 0u64;
        for y in slot_y0..slot_y1 {
            let local_y = y - slot_y0;
            let in_edge = local_y < edge_h || local_y >= slot_h - edge_h;
            for x in slot_x0..slot_x1 {
                let luma = pixel_luma(band_image.get_pixel(x, y));
                if luma >= BRIGHT_LUMA {
                    bright += 1;
                    if in_edge {
                        edge_bright += 1;
                    }
                } else if luma <= DARK_LUMA {
                    dark += 1;
                }
                if in_edge {
                    edge_pixels += 1;
                }
            }
        }
        let count = (slot_x0..slot_x1).len() as u64 * slot_h as u64;
        let bright_ratio = bright as f32 / count as f32;
        let dark_ratio = dark as f32 / count as f32;
        let edge_ratio = edge_bright as f32 / edge_pixels.max(1) as f32;
        let edge_ok = edge_ratio <= EDGE_BRIGHT_RATIO_MAX;
        let strong =
            edge_ok && bright_ratio >= STRONG_BRIGHT_RATIO && dark_ratio >= STRONG_DARK_RATIO;
        let weak = edge_ok && bright_ratio >= WEAK_BRIGHT_RATIO && dark_ratio >= WEAK_DARK_RATIO;
        if strong || weak {
            active_slots += 1;
        }
        total_bright += bright;
        total_dark += dark;
        total_pixels += count;
    }

    let bright_ratio = if total_pixels > 0 {
        total_bright as f32 / total_pixels as f32
    } else {
        0.0
    };
    let dark_ratio = if total_pixels > 0 {
        total_dark as f32 / total_pixels as f32
    } else {
        0.0
    };
    BandGate {
        passed: active_slots >= 2,
        active_slots,
        bright_ratio,
        dark_ratio,
    }
}

/// 标题带 8x8 灰度指纹：用于短时间内相同画面直接复用 OCR 结果。
pub fn band_fingerprint(image: &RgbaImage) -> [u8; 64] {
    let mut fingerprint = [0u8; 64];
    let w = image.width();
    let h = image.height();
    if w < 8 || h < 8 {
        return fingerprint;
    }
    for gy in 0..8u32 {
        for gx in 0..8u32 {
            let x = (((gx * 2 + 1) * w) / 16).min(w - 1);
            let y = (((gy * 2 + 1) * h) / 16).min(h - 1);
            fingerprint[(gy * 8 + gx) as usize] = pixel_luma(image.get_pixel(x, y));
        }
    }
    fingerprint
}

pub fn fingerprint_diff(a: &[u8; 64], b: &[u8; 64]) -> u32 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| x.abs_diff(y) as u32)
        .sum()
}

/// 指纹差异不超过该阈值视为同一批卡片，可复用 10 秒内的 OCR 结果。
pub const FINGERPRINT_REUSE_DIFF: u32 = 60;

#[cfg(test)]
mod tests {
    use image::Rgba;

    use super::*;

    fn gate_for_frame(image: &RgbaImage, layout: &LayoutConfig, width: u32, height: u32) -> BandGate {
        let band = layout.band_bounds(width, height, 0.06).expect("band bounds");
        let band_image = band.crop_from(image).expect("crop band");
        slot_gate(&band_image, layout, band.x, band.y, width, height)
    }

    #[test]
    fn rejects_blank_and_accepts_card_like_slots() {
        let layout = LayoutConfig::default();
        let dark = RgbaImage::from_pixel(1920, 1080, Rgba([20, 22, 28, 255]));
        let gate = gate_for_frame(&dark, &layout, 1920, 1080);
        assert!(!gate.passed, "gate={gate:?}");

        let mut image = dark;
        for slot in &layout.slots[..2] {
            let rect = slot.to_pixel(1920, 1080);
            let y0 = rect.y + rect.height / 3;
            let y1 = rect.y + rect.height * 2 / 3;
            let x0 = rect.x + rect.width / 4;
            let x1 = rect.x + rect.width * 3 / 4;
            for y in y0..y1 {
                for x in x0..x1 {
                    image.put_pixel(x, y, Rgba([235, 238, 245, 255]));
                }
            }
        }
        let gate = gate_for_frame(&image, &layout, 1920, 1080);
        assert!(gate.passed, "gate={gate:?}");
        assert_eq!(gate.active_slots, 2);
    }

    #[test]
    fn rejects_scoreboard_like_rows_touching_slot_edges() {
        let layout = LayoutConfig::default();
        let mut image = RgbaImage::from_pixel(1920, 1080, Rgba([20, 22, 28, 255]));
        // 模拟计分板：左右槽位的亮字/图标一直铺到槽位上下边缘，中间槽位只有居中亮块。
        for index in [0usize, 2] {
            let rect = layout.slots[index].to_pixel(1920, 1080);
            let y0 = rect.y;
            let y1 = rect.y + rect.height / 5;
            for y in y0..y1 {
                for x in rect.x..rect.x + rect.width {
                    image.put_pixel(x, y, Rgba([235, 238, 245, 255]));
                }
            }
        }
        let middle = layout.slots[1].to_pixel(1920, 1080);
        for y in middle.y + middle.height / 3..middle.y + middle.height * 2 / 3 {
            for x in middle.x + middle.width / 4..middle.x + middle.width * 3 / 4 {
                image.put_pixel(x, y, Rgba([235, 238, 245, 255]));
            }
        }
        let gate = gate_for_frame(&image, &layout, 1920, 1080);
        assert!(!gate.passed, "gate={gate:?}");
        assert_eq!(gate.active_slots, 1);
    }

    #[test]
    fn accepts_synthetic_augment_screenshot_title_band() {
        let layout = LayoutConfig::default();
        let image = crate::synthetic::render_augment_screenshot(
            1920,
            1080,
            &crate::synthetic::SAMPLE_AUGMENT_NAMES,
            &layout,
        )
        .expect("render synthetic screenshot");
        let gate = gate_for_frame(&image, &layout, 1920, 1080);
        assert!(gate.passed, "gate={gate:?}");
        assert_eq!(gate.active_slots, 3);
    }

    #[test]
    fn fingerprint_is_stable_and_responsive_to_content_change() {
        let gray = RgbaImage::from_pixel(120, 60, Rgba([40, 40, 40, 255]));
        let white = RgbaImage::from_pixel(120, 60, Rgba([230, 230, 230, 255]));
        let fp_gray = band_fingerprint(&gray);
        let fp_white = band_fingerprint(&white);
        assert_eq!(fingerprint_diff(&fp_gray, &fp_gray), 0);
        assert!(fingerprint_diff(&fp_gray, &fp_white) > FINGERPRINT_REUSE_DIFF);
    }
}
