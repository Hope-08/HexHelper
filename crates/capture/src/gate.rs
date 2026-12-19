use image::RgbaImage;

use crate::layout::LayoutConfig;

/// 以槽位中位亮度为基准的双极性对比度门禁：不再假定卡片一定是“深色底+亮字”，
/// 银色/金色/棱彩卡片的亮底暗字、浅底亮字与渐变高光都能按局部对比度识别。
const FOREGROUND_DELTA: u8 = 42;
const BACKGROUND_DELTA: u8 = 34;
/// 标题笔画只占槽位一小部分，但短标题（如两个字）也至少需要 0.5% 的对比像素。
const MIN_FOREGROUND_RATIO: f32 = 0.005;
const MAX_FOREGROUND_RATIO: f32 = 0.40;
const MIN_BACKGROUND_RATIO: f32 = 0.50;
/// 水平方向避开槽位左右边缘，减少卡框/光晕干扰。
const X_INSET_DIVISOR: u32 = 16;
/// 计分板行/边框等横贯槽位上下边缘的整行前景条应被拒绝。
const EDGE_ROW_FRACTION: f32 = 0.20;
const EDGE_ROW_FOREGROUND_MAX: f32 = 0.68;
/// 上下边缘区域累计前景占比上限：比单行 68% 更严，拦截稀疏计分板文字行。
const MAX_EDGE_FOREGROUND_RATIO: f32 = 0.10;
/// 标题应集中在槽位中间 60% 宽 × 60% 高区域，过滤散落全槽位的纹理/噪点。
const CENTER_REGION_START_PCT: u32 = 20;
const CENTER_REGION_END_PCT: u32 = 80;
const MIN_CENTER_FOREGROUND_SHARE: f32 = 0.45;
/// 前景至少覆盖槽位高度的 8%，避免细线/单行稀疏文字误通过。
const MIN_FOREGROUND_ROW_COVERAGE: f32 = 0.08;
/// 背景在 4×4 网格中的均匀度：至少 75% 的格子具有 >=30% 的背景像素。
const BG_GRID_COLS: u32 = 4;
const BG_GRID_ROWS: u32 = 4;
const BG_CELL_COUNT: usize = 16;
const BG_CELL_MIN_RATIO: f32 = 0.30;
const BG_CELLS_MIN_SHARE: f32 = 0.75;

/// 廉价视觉门禁结果：用于在跑 OCR 之前快速判断 3/4 个槽位是否存在选卡界面。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BandGate {
    pub passed: bool,
    pub active_slots: u8,
    /// 生成该结果的布局槽位数（3 或 4），供识别阶段优先选择胜出布局。
    pub slot_count: u8,
    pub foreground_ratio: f32,
    pub background_ratio: f32,
}

fn pixel_luma(pixel: &image::Rgba<u8>) -> u8 {
    ((pixel[0] as u16 * 30 + pixel[1] as u16 * 59 + pixel[2] as u16 * 11) / 100) as u8
}

fn empty_gate() -> BandGate {
    BandGate {
        passed: false,
        active_slots: 0,
        slot_count: 0,
        foreground_ratio: 0.0,
        background_ratio: 0.0,
    }
}

/// 统计每个槽位相对中位亮度的前景/背景占比，要求至少两个槽位具有居中文字对比度，
/// 且通过中心集中度、上下边缘累计占比、前景行覆盖与背景均匀度约束过滤普通战斗与计分板。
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
        return empty_gate();
    }

    let slot_count = layout.slots.len() as u8;
    let mut active_slots = 0u8;
    let mut total_foreground = 0u64;
    let mut total_background = 0u64;
    let mut total_pixels = 0u64;
    for slot in &layout.slots {
        let rect = slot.to_pixel(frame_width, frame_height);
        let slot_x0 = rect.x.saturating_sub(origin_x).min(band_w);
        let slot_y0 = rect.y.saturating_sub(origin_y).min(band_h);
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
        let slot_w = slot_x1 - slot_x0;
        let inset = (slot_w / X_INSET_DIVISOR).max(1);
        let x0 = slot_x0.saturating_add(inset).min(slot_x1);
        let x1 = slot_x1.saturating_sub(inset).max(x0);
        if x1 <= x0 {
            continue;
        }
        let slot_h = slot_y1 - slot_y0;
        let sample_w = x1 - x0;

        let mut histogram = [0u32; 256];
        for y in slot_y0..slot_y1 {
            for x in x0..x1 {
                histogram[pixel_luma(band_image.get_pixel(x, y)) as usize] += 1;
            }
        }
        let count = sample_w as u64 * slot_h as u64;
        let half = (count / 2) as u32;
        let mut cumulative = 0u32;
        let mut median = 0u8;
        for (luma, &amount) in histogram.iter().enumerate() {
            cumulative = cumulative.saturating_add(amount);
            if cumulative > half {
                median = luma as u8;
                break;
            }
        }

        let edge_h = ((slot_h as f32 * EDGE_ROW_FRACTION).round() as u32).max(1);
        let mut foreground = 0u64;
        let mut background = 0u64;
        let mut foreground_rows = 0u32;
        let mut max_edge_row_coverage = 0.0f32;
        let mut center_foreground = 0u64;
        let mut edge_foreground = 0u64;
        let mut edge_pixels = 0u64;
        let mut cell_background = [0u32; BG_CELL_COUNT];
        let mut cell_pixels = [0u32; BG_CELL_COUNT];
        for y in slot_y0..slot_y1 {
            let local_y = y - slot_y0;
            let in_edge = local_y < edge_h || local_y >= slot_h.saturating_sub(edge_h);
            let in_center_y = local_y * 100 >= slot_h * CENTER_REGION_START_PCT
                && local_y * 100 < slot_h * CENTER_REGION_END_PCT;
            let cell_y = ((local_y * BG_GRID_ROWS) / slot_h).min(BG_GRID_ROWS - 1);
            let mut row_foreground = 0u32;
            for x in x0..x1 {
                let local_x = x - x0;
                let luma = pixel_luma(band_image.get_pixel(x, y));
                let delta = luma.abs_diff(median);
                let cell_x = ((local_x * BG_GRID_COLS) / sample_w).min(BG_GRID_COLS - 1);
                let cell_index = (cell_y * BG_GRID_COLS + cell_x) as usize;
                cell_pixels[cell_index] += 1;
                if delta >= FOREGROUND_DELTA {
                    foreground += 1;
                    row_foreground += 1;
                    let in_center_x = local_x * 100 >= sample_w * CENTER_REGION_START_PCT
                        && local_x * 100 < sample_w * CENTER_REGION_END_PCT;
                    if in_center_x && in_center_y {
                        center_foreground += 1;
                    }
                }
                if delta <= BACKGROUND_DELTA {
                    background += 1;
                    cell_background[cell_index] += 1;
                }
                if in_edge {
                    edge_pixels += 1;
                    if delta >= FOREGROUND_DELTA {
                        edge_foreground += 1;
                    }
                }
            }
            if row_foreground > 0 {
                foreground_rows += 1;
            }
            if in_edge {
                let coverage = row_foreground as f32 / sample_w as f32;
                if coverage > max_edge_row_coverage {
                    max_edge_row_coverage = coverage;
                }
            }
        }

        let foreground_ratio = foreground as f32 / count as f32;
        let background_ratio = background as f32 / count as f32;
        let center_share = if foreground > 0 {
            center_foreground as f32 / foreground as f32
        } else {
            0.0
        };
        let edge_ratio = if edge_pixels > 0 {
            edge_foreground as f32 / edge_pixels as f32
        } else {
            0.0
        };
        let foreground_row_coverage = foreground_rows as f32 / slot_h as f32;
        let uniform_cells = (0..BG_CELL_COUNT)
            .filter(|&index| {
                let total = cell_pixels[index].max(1) as f32;
                cell_background[index] as f32 / total >= BG_CELL_MIN_RATIO
            })
            .count();
        let background_uniform =
            uniform_cells as f32 / BG_CELL_COUNT as f32 >= BG_CELLS_MIN_SHARE;
        let edge_line = max_edge_row_coverage >= EDGE_ROW_FOREGROUND_MAX;
        let active = !edge_line
            && edge_ratio <= MAX_EDGE_FOREGROUND_RATIO
            && center_share >= MIN_CENTER_FOREGROUND_SHARE
            && foreground_row_coverage >= MIN_FOREGROUND_ROW_COVERAGE
            && background_uniform
            && foreground_ratio >= MIN_FOREGROUND_RATIO
            && foreground_ratio <= MAX_FOREGROUND_RATIO
            && background_ratio >= MIN_BACKGROUND_RATIO;
        if active {
            active_slots += 1;
        }
        total_foreground += foreground;
        total_background += background;
        total_pixels += count;
    }

    let foreground_ratio = if total_pixels > 0 {
        total_foreground as f32 / total_pixels as f32
    } else {
        0.0
    };
    let background_ratio = if total_pixels > 0 {
        total_background as f32 / total_pixels as f32
    } else {
        0.0
    };
    BandGate {
        passed: active_slots >= 2,
        active_slots,
        slot_count,
        foreground_ratio,
        background_ratio,
    }
}

/// 汇总 3/4 槽候选布局的门禁结果：任一布局达到门槛即允许进入 OCR，并附带胜出布局槽位数。
pub fn offer_gate(
    band_image: &RgbaImage,
    base_layout: &LayoutConfig,
    origin_x: u32,
    origin_y: u32,
    frame_width: u32,
    frame_height: u32,
) -> BandGate {
    let mut best = empty_gate();
    for layout in base_layout.offer_layouts() {
        let gate = slot_gate(
            band_image,
            &layout,
            origin_x,
            origin_y,
            frame_width,
            frame_height,
        );
        let better = (gate.passed && !best.passed)
            || (gate.passed == best.passed && gate.active_slots > best.active_slots)
            || (gate.passed == best.passed
                && gate.active_slots == best.active_slots
                && gate.foreground_ratio > best.foreground_ratio);
        if better {
            best = gate;
        }
    }
    best
}

/// 标题带 8x8 块均值灰度指纹：每格取块内平均亮度，降低流光/悬停小波动导致的指纹抖动。
pub fn band_fingerprint(image: &RgbaImage) -> [u8; 64] {
    let mut fingerprint = [0u8; 64];
    let w = image.width();
    let h = image.height();
    if w < 8 || h < 8 {
        return fingerprint;
    }
    for gy in 0..8u32 {
        let y0 = (gy * h) / 8;
        let y1 = ((gy + 1) * h) / 8;
        if y1 <= y0 {
            continue;
        }
        for gx in 0..8u32 {
            let x0 = (gx * w) / 8;
            let x1 = ((gx + 1) * w) / 8;
            if x1 <= x0 {
                continue;
            }
            let mut sum = 0u64;
            let mut count = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    sum += pixel_luma(image.get_pixel(x, y)) as u64;
                    count += 1;
                }
            }
            fingerprint[(gy * 8 + gx) as usize] = (sum / count.max(1)) as u8;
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

/// 指纹差异不超过该阈值视为同一批卡片：64 格平均每格允许约 2 级亮度波动。
pub const FINGERPRINT_REUSE_DIFF: u32 = 128;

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
        assert_eq!(gate.slot_count, 3);
    }

    #[test]
    fn accepts_light_card_with_dark_text_and_short_title() {
        let layout = LayoutConfig::default();
        let mut image = RgbaImage::from_pixel(1920, 1080, Rgba([18, 20, 26, 255]));
        for (index, slot) in layout.slots.iter().enumerate() {
            let rect = slot.to_pixel(1920, 1080);
            for y in rect.y..rect.y + rect.height {
                for x in rect.x..rect.x + rect.width {
                    image.put_pixel(x, y, Rgba([205, 210, 218, 255]));
                }
            }
            // 亮色卡面 + 深色短标题（两字只在中间占一小块）。
            let block_w = if index == 0 { rect.width / 4 } else { rect.width / 2 };
            let x0 = rect.x + (rect.width - block_w) / 2;
            let x1 = x0 + block_w;
            let y0 = rect.y + rect.height / 3;
            let y1 = rect.y + rect.height * 2 / 3;
            for y in y0..y1 {
                for x in x0..x1 {
                    image.put_pixel(x, y, Rgba([40, 44, 52, 255]));
                }
            }
        }
        let gate = gate_for_frame(&image, &layout, 1920, 1080);
        assert!(gate.passed, "gate={gate:?}");
        assert_eq!(gate.active_slots, 3);
    }

    #[test]
    fn accepts_silver_and_white_card_surfaces() {
        let layout = LayoutConfig::default();
        for surface in [Rgba([232, 236, 242, 255]), Rgba([180, 186, 196, 255])] {
            let mut image = RgbaImage::from_pixel(1920, 1080, Rgba([18, 20, 26, 255]));
            for slot in &layout.slots {
                let rect = slot.to_pixel(1920, 1080);
                for y in rect.y..rect.y + rect.height {
                    for x in rect.x..rect.x + rect.width {
                        image.put_pixel(x, y, surface);
                    }
                }
                let x0 = rect.x + rect.width * 5 / 16;
                let x1 = rect.x + rect.width * 11 / 16;
                let y0 = rect.y + rect.height * 3 / 10;
                let y1 = rect.y + rect.height * 7 / 10;
                for y in y0..y1 {
                    for x in x0..x1 {
                        image.put_pixel(x, y, Rgba([36, 40, 48, 255]));
                    }
                }
            }
            let gate = gate_for_frame(&image, &layout, 1920, 1080);
            assert!(gate.passed, "surface={surface:?} gate={gate:?}");
            assert_eq!(gate.active_slots, 3);
        }
    }

    #[test]
    fn rejects_sparse_scoreboard_rows_without_full_width_line() {
        let layout = LayoutConfig::default();
        let mut image = RgbaImage::from_pixel(1920, 1080, Rgba([20, 22, 28, 255]));
        // 每个槽位顶部边缘 15% 高度内画稀疏亮条（覆盖率约 1/3），不形成整行横贯。
        for slot in &layout.slots {
            let rect = slot.to_pixel(1920, 1080);
            let y1 = rect.y + rect.height * 15 / 100;
            for y in rect.y..y1 {
                let mut x = rect.x + 4;
                while x + 8 < rect.x + rect.width {
                    for px in x..(x + 8) {
                        image.put_pixel(px, y, Rgba([235, 238, 245, 255]));
                    }
                    x += 24;
                }
            }
        }
        let gate = gate_for_frame(&image, &layout, 1920, 1080);
        assert!(!gate.passed, "gate={gate:?}");
    }

    #[test]
    fn rejects_dark_texture_and_noise_blocks() {
        let layout = LayoutConfig::default();
        let mut image = RgbaImage::from_pixel(1920, 1080, Rgba([34, 36, 42, 255]));
        // 暗色噪点纹理：中位数仍偏暗，但亮斑均匀散落多个槽位（旧门禁会误通过）。
        for slot in &layout.slots {
            let rect = slot.to_pixel(1920, 1080);
            for y in rect.y..rect.y + rect.height {
                for x in rect.x..rect.x + rect.width {
                    let hash = (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663);
                    if hash % 13 == 0 {
                        image.put_pixel(x, y, Rgba([150, 155, 165, 255]));
                    }
                }
            }
        }
        let gate = gate_for_frame(&image, &layout, 1920, 1080);
        assert!(!gate.passed, "gate={gate:?}");
    }

    #[test]
    fn four_card_offer_passes_gate() {
        let base = LayoutConfig::default();
        let four = base.with_slot_count(4).expect("derive four slots");
        let names = ["无限循环往复", "珠光护手", "尤里卡", "循环往复"];
        let image = crate::synthetic::render_augment_screenshot(1920, 1080, &names, &four)
            .expect("render synthetic four-card screenshot");
        let band = base.offer_band_bounds(1920, 1080, 0.06).expect("offer band");
        let band_image = band.crop_from(&image).expect("crop band");
        let gate = offer_gate(&band_image, &base, band.x, band.y, 1920, 1080);
        assert!(gate.passed, "gate={gate:?}");
        assert!(gate.active_slots >= 2);
        assert_eq!(gate.slot_count, 4);
    }

    #[test]
    fn fingerprint_is_stable_and_responsive_to_content_change() {
        let gray = RgbaImage::from_pixel(120, 60, Rgba([40, 40, 40, 255]));
        let white = RgbaImage::from_pixel(120, 60, Rgba([230, 230, 230, 255]));
        let fp_gray = band_fingerprint(&gray);
        let fp_white = band_fingerprint(&white);
        assert_eq!(fingerprint_diff(&fp_gray, &fp_gray), 0);
        assert!(fingerprint_diff(&fp_gray, &fp_white) > FINGERPRINT_REUSE_DIFF);

        let mut hovered = gray.clone();
        for y in 10..30 {
            for x in 20..70 {
                let pixel = hovered.get_pixel_mut(x, y);
                pixel[0] = 43;
                pixel[1] = 43;
                pixel[2] = 43;
            }
        }
        let fp_hovered = band_fingerprint(&hovered);
        assert!(fingerprint_diff(&fp_gray, &fp_hovered) <= FINGERPRINT_REUSE_DIFF);
    }
}
