use std::sync::OnceLock;

use image::imageops::{self, FilterType};
use image::{GrayImage, Luma, RgbaImage};

use crate::error::CaptureError;
use crate::window::ClientArea;
use crate::window_capture::capture_screen_rect;

/// 商店搜索栏在客户区中的归一化位置：横向以客户区高度为单位相对屏幕中心，
/// 纵向按客户区高度比例。LOL 商店 UI 随高度缩放且大致居中，因此该坐标在
/// 16:9 / 21:9 与不同分辨率下都稳定落在搜索栏附近。
const SEARCH_U0: f64 = -0.592;
const SEARCH_U1: f64 = 0.128;
const SEARCH_V0: f64 = 0.155;
const SEARCH_V1: f64 = 0.270;

/// 归一化搜索窗口尺寸（真实 2560×1440 画面下约 1036×166 像素）。
const CANONICAL_W: u32 = 256;
const CANONICAL_H: u32 = 41;

/// 多尺度容忍游戏 UI 缩放设置差异；偏移搜索容忍不同宽高比下的水平位移。
const TEMPLATE_SCALES: [f32; 12] = [
    0.75, 0.80, 0.85, 0.90, 0.95, 1.00, 1.05, 1.10, 1.15, 1.20, 1.25, 1.30,
];
const SEARCH_OFFSET_X: i32 = 24;
const SEARCH_OFFSET_Y: i32 = 8;
const COARSE_STEP: i32 = 4;
const REFINE_RADIUS: i32 = 2;

/// 内嵌的真实商店搜索框左侧灰度模板（38×17，取自 2560×1440 客户端归一化窗口）。
const TEMPLATE_GRAY: &[u8] = include_bytes!("shop_search_template.gray");
const TEMPLATE_W: u32 = 38;
const TEMPLATE_H: u32 = 17;
const TEMPLATE_ORIGIN_X: u32 = 32;
const TEMPLATE_ORIGIN_Y: u32 = 14;

/// 主模板包含搜索框左缘 + 放大镜 + 占位文字，区分度最高；
/// 兜底模板只取左缘 + 放大镜（不依赖占位文字），用户输入搜索词时仍能命中。
/// 阈值保留足够余量过滤战斗画面里的高亮 UI 误匹配，同时不依赖占位文字状态。
const FULL_MIN_SCORE: f32 = 0.78;
const MAGNIFIER_MIN_SCORE: f32 = 0.86;
/// 同一商店搜索框在连续帧间的尺度/位置允许的微小抖动（归一化窗口 256×41）。
const SAME_BOX_SCALE_TOLERANCE: f32 = 0.026;
const SAME_BOX_OFFSET_TOLERANCE: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ShopGate {
    pub passed: bool,
    pub score: f32,
    pub scale: f32,
    pub offset_x: i32,
    pub offset_y: i32,
}

impl ShopGate {
    pub fn rejected() -> Self {
        Self {
            passed: false,
            score: -1.0,
            scale: 0.0,
            offset_x: 0,
            offset_y: 0,
        }
    }

    /// 连续命中是否仍锁定同一处搜索框；防止战斗画面里不同位置的
    /// 瞬时高亮被累计成稳定的“商店已打开”。
    pub fn matches_same_box(&self, previous: &ShopGate) -> bool {
        self.passed
            && previous.passed
            && (self.scale - previous.scale).abs() <= SAME_BOX_SCALE_TOLERANCE
            && (self.offset_x - previous.offset_x).abs() <= SAME_BOX_OFFSET_TOLERANCE
            && (self.offset_y - previous.offset_y).abs() <= SAME_BOX_OFFSET_TOLERANCE
    }
}

#[derive(Clone, Copy)]
struct TemplateSpec {
    /// 模板在 38×17 基础模板中的裁剪区域。
    crop_x: u32,
    crop_y: u32,
    crop_w: u32,
    crop_h: u32,
    canonical_x: u32,
    canonical_y: u32,
    min_score: f32,
}

const FULL_TEMPLATE: TemplateSpec = TemplateSpec {
    crop_x: 0,
    crop_y: 0,
    crop_w: 38,
    crop_h: 17,
    canonical_x: TEMPLATE_ORIGIN_X,
    canonical_y: TEMPLATE_ORIGIN_Y,
    min_score: FULL_MIN_SCORE,
};

const MAGNIFIER_TEMPLATE: TemplateSpec = TemplateSpec {
    crop_x: 0,
    crop_y: 0,
    crop_w: 17,
    crop_h: 17,
    canonical_x: TEMPLATE_ORIGIN_X,
    canonical_y: TEMPLATE_ORIGIN_Y,
    min_score: MAGNIFIER_MIN_SCORE,
};

struct PreparedTemplate {
    spec: TemplateSpec,
    scale: f32,
    width: i32,
    height: i32,
    base_x: i32,
    base_y: i32,
    /// 零均值、单位 L2 范数的模板像素，直接与图像块做点积。
    values: Vec<f32>,
}

fn pixel_luma(pixel: &image::Rgba<u8>) -> u8 {
    ((pixel[0] as u16 * 30 + pixel[1] as u16 * 59 + pixel[2] as u16 * 11) / 100) as u8
}

fn to_gray(image: &RgbaImage) -> GrayImage {
    let mut gray = GrayImage::new(image.width(), image.height());
    for (x, y, pixel) in image.enumerate_pixels() {
        gray.put_pixel(x, y, Luma([pixel_luma(pixel)]));
    }
    gray
}

fn prepare_templates() -> Vec<PreparedTemplate> {
    let full_base = GrayImage::from_raw(TEMPLATE_W, TEMPLATE_H, TEMPLATE_GRAY.to_vec())
        .expect("商店模板尺寸与内嵌数据不一致");
    let mut prepared = Vec::new();
    for spec in [FULL_TEMPLATE, MAGNIFIER_TEMPLATE] {
        let base = imageops::crop_imm(
            &full_base,
            spec.crop_x,
            spec.crop_y,
            spec.crop_w,
            spec.crop_h,
        )
        .to_image();
        let center_x = spec.canonical_x as i32 + spec.crop_w as i32 / 2;
        let center_y = spec.canonical_y as i32 + spec.crop_h as i32 / 2;
        for scale in TEMPLATE_SCALES {
            let width = ((spec.crop_w as f32 * scale).round() as u32).max(8);
            let height = ((spec.crop_h as f32 * scale).round() as u32).max(4);
            let scaled = imageops::resize(&base, width, height, FilterType::Triangle);
            let mut values: Vec<f32> = scaled.pixels().map(|p| p[0] as f32).collect();
            let count = values.len() as f32;
            let mean = values.iter().sum::<f32>() / count;
            let mut norm_sq = 0.0f32;
            for value in &mut values {
                *value -= mean;
                norm_sq += *value * *value;
            }
            let norm = norm_sq.sqrt();
            if norm <= 1e-3 {
                continue;
            }
            for value in &mut values {
                *value /= norm;
            }
            prepared.push(PreparedTemplate {
                spec,
                scale,
                width: width as i32,
                height: height as i32,
                base_x: center_x - width as i32 / 2,
                base_y: center_y - height as i32 / 2,
                values,
            });
        }
    }
    prepared
}

fn templates() -> &'static [PreparedTemplate] {
    static TEMPLATES: OnceLock<Vec<PreparedTemplate>> = OnceLock::new();
    TEMPLATES.get_or_init(prepare_templates)
}

fn normalized_cross_correlation(
    image: &GrayImage,
    template: &PreparedTemplate,
    origin_x: i32,
    origin_y: i32,
) -> f32 {
    let width = template.width;
    let height = template.height;
    if origin_x < 0
        || origin_y < 0
        || origin_x + width > image.width() as i32
        || origin_y + height > image.height() as i32
    {
        return -1.0;
    }
    let raw = image.as_raw();
    let image_width = image.width() as usize;
    let mut sum = 0.0f32;
    let mut sum_sq = 0.0f32;
    let mut dot = 0.0f32;
    let mut index = 0usize;
    for y in 0..height {
        let row_offset = ((origin_y + y) as usize) * image_width + origin_x as usize;
        for x in 0..width {
            let luma = raw[row_offset + x as usize] as f32;
            sum += luma;
            sum_sq += luma * luma;
            dot += luma * template.values[index];
            index += 1;
        }
    }
    let count = (width * height) as f32;
    let variance = sum_sq - sum * sum / count;
    if variance <= 1e-3 {
        return -1.0;
    }
    dot / variance.sqrt()
}

struct MatchResult {
    score: f32,
    scale: f32,
    offset_x: i32,
    offset_y: i32,
}

/// 在给定模板规格内做粗到细的多尺度/带偏移搜索，返回该规格的最高分。
fn best_match_for_spec(image: &GrayImage, spec: TemplateSpec) -> MatchResult {
    let mut best = MatchResult {
        score: -1.0,
        scale: 0.0,
        offset_x: 0,
        offset_y: 0,
    };
    for template in templates()
        .iter()
        .filter(|template| template.spec.crop_w == spec.crop_w && template.spec.crop_h == spec.crop_h)
    {
        let mut local_best = (-1.0f32, template.base_x, template.base_y);
        let mut dy = -SEARCH_OFFSET_Y;
        while dy <= SEARCH_OFFSET_Y {
            let mut dx = -SEARCH_OFFSET_X;
            while dx <= SEARCH_OFFSET_X {
                let x = template.base_x + dx;
                let y = template.base_y + dy;
                let score = normalized_cross_correlation(image, template, x, y);
                if score > local_best.0 {
                    local_best = (score, x, y);
                }
                dx += COARSE_STEP;
            }
            dy += COARSE_STEP;
        }
        // 在粗搜最优点附近步长 1 精化，补齐步长间隔。
        for refine_y in -REFINE_RADIUS..=REFINE_RADIUS {
            for refine_x in -REFINE_RADIUS..=REFINE_RADIUS {
                if refine_x == 0 && refine_y == 0 {
                    continue;
                }
                let x = local_best.1 + refine_x;
                let y = local_best.2 + refine_y;
                let score = normalized_cross_correlation(image, template, x, y);
                if score > local_best.0 {
                    local_best = (score, x, y);
                }
            }
        }
        if local_best.0 > best.score {
            best = MatchResult {
                score: local_best.0,
                scale: template.scale,
                offset_x: local_best.1,
                offset_y: local_best.2,
            };
        }
    }
    best
}

/// 计算商店搜索栏截取区域（物理屏幕像素），按客户区高度缩放并以屏幕中心定位。
pub fn shop_search_rect(client_area: &ClientArea) -> (i32, i32, u32, u32) {
    let width = client_area.width as f64;
    let height = client_area.height as f64;
    if width < 1.0 || height < 1.0 {
        return (client_area.screen_x, client_area.screen_y, 1, 1);
    }
    let center_x = width / 2.0;
    let x0 = (center_x + SEARCH_U0 * height)
        .round()
        .clamp(0.0, (width - 1.0).max(0.0)) as i32;
    let x1 = (center_x + SEARCH_U1 * height)
        .round()
        .clamp(0.0, width) as i32;
    let y0 = (SEARCH_V0 * height)
        .round()
        .clamp(0.0, (height - 1.0).max(0.0)) as i32;
    let y1 = (SEARCH_V1 * height).round().clamp(0.0, height) as i32;
    let max_w = (client_area.width as i32 - x0).max(1) as u32;
    let max_h = (client_area.height as i32 - y0).max(1) as u32;
    let rect_w = ((x1 - x0).max(1) as u32).min(max_w);
    let rect_h = ((y1 - y0).max(1) as u32).min(max_h);
    (
        client_area.screen_x + x0,
        client_area.screen_y + y0,
        rect_w,
        rect_h,
    )
}

fn canonical_gray(search_window: &RgbaImage) -> GrayImage {
    if search_window.width() == CANONICAL_W && search_window.height() == CANONICAL_H {
        return to_gray(search_window);
    }
    let resized = imageops::resize(search_window, CANONICAL_W, CANONICAL_H, FilterType::Triangle);
    let mut gray = GrayImage::new(CANONICAL_W, CANONICAL_H);
    for (x, y, pixel) in resized.enumerate_pixels() {
        gray.put_pixel(x, y, Luma([pixel_luma(pixel)]));
    }
    gray
}

/// 对商店搜索栏截取图做归一化多尺度模板匹配。
/// 模板为商店独有的“放大镜 + 圆角搜索框”局部 UI，不会出现在对局/选卡/计分板上，
/// 因此不再依赖容易受暗色地形或阵亡灰屏影响的亮度启发式。
pub fn detect_shop_open(search_window: &RgbaImage) -> ShopGate {
    let width = search_window.width();
    let height = search_window.height();
    if width < 40 || height < 12 {
        return ShopGate::rejected();
    }
    let gray = canonical_gray(search_window);
    let full = best_match_for_spec(&gray, FULL_TEMPLATE);
    let magnifier = best_match_for_spec(&gray, MAGNIFIER_TEMPLATE);
    let full_passed = full.score >= FULL_TEMPLATE.min_score;
    let magnifier_passed = magnifier.score >= MAGNIFIER_TEMPLATE.min_score;
    let passed = full_passed || magnifier_passed;
    let matched = match (full_passed, magnifier_passed) {
        (true, true) => {
            if magnifier.score > full.score {
                magnifier
            } else {
                full
            }
        }
        (true, false) => full,
        (false, true) => magnifier,
        (false, false) => {
            if magnifier.score > full.score {
                magnifier
            } else {
                full
            }
        }
    };
    ShopGate {
        passed,
        score: matched.score,
        scale: matched.scale,
        offset_x: matched.offset_x,
        offset_y: matched.offset_y,
    }
}

/// 截取商店搜索栏区域并匹配模板。仅使用现有 GDI 小区域截图，失败或空白帧返回未打开。
pub fn probe_shop_open(client_area: &ClientArea) -> Result<ShopGate, CaptureError> {
    let (x, y, width, height) = shop_search_rect(client_area);
    let image = capture_screen_rect(x, y, width, height)?;
    if crate::window_capture::is_blank_frame(&image) {
        return Ok(ShopGate::rejected());
    }
    Ok(detect_shop_open(&image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    const POSITIVE_WINDOW: &[u8] = include_bytes!("../tests/fixtures/shop_positive_window.gray");
    const NEGATIVE_WINDOW: &[u8] = include_bytes!("../tests/fixtures/shop_negative_window.gray");

    fn window_image(raw: &[u8]) -> RgbaImage {
        assert_eq!(raw.len(), (CANONICAL_W * CANONICAL_H) as usize);
        let mut image = RgbaImage::new(CANONICAL_W, CANONICAL_H);
        for (index, &luma) in raw.iter().enumerate() {
            let x = index as u32 % CANONICAL_W;
            let y = index as u32 / CANONICAL_W;
            image.put_pixel(x, y, Rgba([luma, luma, luma, 255]));
        }
        image
    }

    #[test]
    fn detects_real_shop_search_window() {
        let gate = detect_shop_open(&window_image(POSITIVE_WINDOW));
        assert!(gate.passed, "gate={gate:?}");
        assert!(gate.score >= 0.9, "gate={gate:?}");
    }

    #[test]
    fn detects_shop_after_search_text_changes() {
        let mut image = window_image(POSITIVE_WINDOW);
        // 清空模板里的占位文字区域，模拟用户正在搜索框输入内容。
        let background = *image.get_pixel(60, 30);
        for y in TEMPLATE_ORIGIN_Y..(TEMPLATE_ORIGIN_Y + TEMPLATE_H) {
            for x in (TEMPLATE_ORIGIN_X + 16)..(TEMPLATE_ORIGIN_X + TEMPLATE_W) {
                image.put_pixel(x, y, background);
            }
        }
        let gate = detect_shop_open(&image);
        assert!(gate.passed, "gate={gate:?}");
    }

    #[test]
    fn rejects_real_gameplay_window() {
        let gate = detect_shop_open(&window_image(NEGATIVE_WINDOW));
        assert!(!gate.passed, "gate={gate:?}");
        assert!(gate.score < 0.55, "gate={gate:?}");
    }

    #[test]
    fn rejects_blank_and_gradient_frames() {
        let blank = RgbaImage::from_pixel(768, 124, Rgba([8, 10, 16, 255]));
        assert!(!detect_shop_open(&blank).passed);

        let mut gradient = RgbaImage::new(768, 124);
        for y in 0..gradient.height() {
            for x in 0..gradient.width() {
                let r = ((x * 255) / gradient.width()) as u8;
                let g = ((y * 255) / gradient.height()) as u8;
                gradient.put_pixel(x, y, Rgba([r / 3, g / 2, 120, 255]));
            }
        }
        assert!(!detect_shop_open(&gradient).passed);
    }

    #[test]
    fn rejects_dark_gameplay_with_bright_effects_and_ui_noise() {
        let mut gameplay = RgbaImage::from_pixel(768, 124, Rgba([22, 28, 42, 255]));
        for y in 0..gameplay.height() {
            for x in 0..gameplay.width() {
                if x > 420 || y < 26 {
                    gameplay.put_pixel(x, y, Rgba([78, 126, 168, 255]));
                } else if (x + y) % 31 == 0 {
                    gameplay.put_pixel(x, y, Rgba([205, 160, 62, 255]));
                } else if (x * 7 + y * 5) % 67 == 0 {
                    gameplay.put_pixel(x, y, Rgba([168, 85, 247, 255]));
                }
            }
        }
        assert!(!detect_shop_open(&gameplay).passed);
    }

    #[test]
    fn tolerates_ui_scale_and_position_shift() {
        let source = window_image(POSITIVE_WINDOW);
        let scaled_w = (CANONICAL_W as f32 * 0.90).round() as u32;
        let scaled_h = (CANONICAL_H as f32 * 0.90).round() as u32;
        let scaled = imageops::resize(&source, scaled_w, scaled_h, FilterType::Triangle);
        let mut canvas =
            RgbaImage::from_pixel(CANONICAL_W, CANONICAL_H, Rgba([6, 12, 22, 255]));
        imageops::overlay(&mut canvas, &scaled, 5, 2);
        let gate = detect_shop_open(&canvas);
        assert!(gate.passed, "gate={gate:?}");
    }

    #[test]
    fn shop_gate_requires_same_box_geometry() {
        let base = ShopGate {
            passed: true,
            score: 0.95,
            scale: 1.0,
            offset_x: 32,
            offset_y: 14,
        };
        assert!(base.matches_same_box(&ShopGate {
            offset_x: 34,
            offset_y: 13,
            ..base
        }));
        assert!(!base.matches_same_box(&ShopGate {
            offset_x: 36,
            ..base
        }));
        assert!(!base.matches_same_box(&ShopGate {
            scale: 0.95,
            ..base
        }));
        assert!(!ShopGate::rejected().matches_same_box(&base));
    }

    #[test]
    fn shop_search_rect_stays_inside_client_area() {
        let area = ClientArea {
            screen_x: 100,
            screen_y: 50,
            width: 1920,
            height: 1080,
            window_x: 0,
            window_y: 0,
            window_width: 1920,
            window_height: 1080,
        };
        let (x, y, w, h) = shop_search_rect(&area);
        assert!(x >= area.screen_x);
        assert!(y >= area.screen_y);
        assert!(x + w as i32 <= area.screen_x + area.width as i32);
        assert!(y + h as i32 <= area.screen_y + area.height as i32);
        assert!(w > 0 && h > 0);
        let wide = ClientArea {
            width: 2560,
            height: 1440,
            ..area
        };
        let (wx, wy, ww, wh) = shop_search_rect(&wide);
        assert_eq!((wx, wy, ww, wh), (100 + 428, 50 + 223, 1036, 166));
    }
}
