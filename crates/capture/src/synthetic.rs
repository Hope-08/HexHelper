use fontdue::layout::{CoordinateSystem, HorizontalAlign, Layout, LayoutSettings, TextStyle, VerticalAlign, WrapStyle};
use fontdue::{Font, FontSettings};
use image::{Rgba, RgbaImage};

use crate::error::CaptureError;
use crate::geo::PixelRect;
use crate::layout::LayoutConfig;

pub const SAMPLE_AUGMENT_NAMES: [&str; 3] = ["无限循环往复", "珠光护手", "尤里卡"];

const SAMPLE_AUGMENT_DESCRIPTIONS: [&str; 3] = [
    "获得60技能急速，外加每次参与击杀3技能急速。",
    "你的技能可以造成暴击，造成145%总伤害。",
    "获得相当于30%法术强度的技能急速。",
];

fn load_windows_chinese_font() -> Result<Font, CaptureError> {
    let candidates = [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/simhei.ttf",
        "C:/Windows/Fonts/simsun.ttc",
    ];
    for path in candidates {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if let Ok(font) = Font::from_bytes(
            bytes,
            FontSettings {
                collection_index: 0,
                ..Default::default()
            },
        ) {
            return Ok(font);
        }
    }
    Err(CaptureError::Font(format!(
        "未找到可用的 Windows 中文字体，尝试路径: {}",
        candidates.join(", ")
    )))
}

fn fill_rect(image: &mut RgbaImage, x0: i32, y0: i32, x1: i32, y1: i32, color: Rgba<u8>) {
    let x0 = x0.max(0) as u32;
    let y0 = y0.max(0) as u32;
    let x1 = x1.min(image.width() as i32).max(0) as u32;
    let y1 = y1.min(image.height() as i32).max(0) as u32;
    for y in y0..y1 {
        for x in x0..x1 {
            image.put_pixel(x, y, color);
        }
    }
}

fn stroke_rect(
    image: &mut RgbaImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    thickness: i32,
    color: Rgba<u8>,
) {
    fill_rect(image, x0, y0, x1, y0 + thickness, color);
    fill_rect(image, x0, y1 - thickness, x1, y1, color);
    fill_rect(image, x0, y0, x0 + thickness, y1, color);
    fill_rect(image, x1 - thickness, y0, x1, y1, color);
}

#[allow(clippy::too_many_arguments)]
fn draw_text_block(
    image: &mut RgbaImage,
    font: &Font,
    text: &str,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    px: f32,
    color: Rgba<u8>,
    horizontal: HorizontalAlign,
    vertical: VerticalAlign,
) {
    if text.is_empty() || width <= 0.0 || height <= 0.0 {
        return;
    }
    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.reset(&LayoutSettings {
        x,
        y,
        max_width: Some(width),
        max_height: Some(height),
        horizontal_align: horizontal,
        vertical_align: vertical,
        wrap_style: WrapStyle::Letter,
        ..Default::default()
    });
    layout.append(&[font], &TextStyle::new(text, px, 0));
    for glyph in layout.glyphs() {
        let (metrics, bitmap) = font.rasterize_config(glyph.key);
        let gx = glyph.x.round() as i32;
        let gy = glyph.y.round() as i32;
        for row in 0..metrics.height {
            for column in 0..metrics.width {
                let coverage = bitmap[row * metrics.width + column];
                if coverage == 0 {
                    continue;
                }
                let px_x = gx + column as i32;
                let px_y = gy + row as i32;
                if px_x < 0
                    || px_y < 0
                    || px_x >= image.width() as i32
                    || px_y >= image.height() as i32
                {
                    continue;
                }
                let alpha = coverage as f32 / 255.0;
                let pixel = image.get_pixel_mut(px_x as u32, px_y as u32);
                for channel in 0..3 {
                    pixel.0[channel] = (pixel.0[channel] as f32 * (1.0 - alpha)
                        + color.0[channel] as f32 * alpha)
                        .round() as u8;
                }
            }
        }
    }
}

/// 使用 Windows 系统自带中文字体渲染海克斯 3/4 选一模拟截图（与布局使用同一套中心锚点坐标）。
pub fn render_augment_screenshot(
    width: u32,
    height: u32,
    names: &[&str],
    layout: &LayoutConfig,
) -> Result<RgbaImage, CaptureError> {
    layout.validate()?;
    let font = load_windows_chinese_font()?;
    let mut image = RgbaImage::from_pixel(width, height, Rgba([12, 18, 28, 255]));
    let h = height as f32;
    let slot_count = layout.slots.len();
    let title = if slot_count == 4 {
        "海克斯强化 · 四选一"
    } else {
        "海克斯强化 · 三选一"
    };
    let key_hint = (1..=slot_count)
        .map(|index| index.to_string())
        .collect::<Vec<_>>()
        .join(" / ");

    // 顶部标题与底部提示，贴近游戏内海克斯选择界面。
    draw_text_block(
        &mut image,
        &font,
        title,
        0.0,
        h * 0.08,
        width as f32,
        h * 0.06,
        h * 0.034,
        Rgba([225, 205, 150, 255]),
        HorizontalAlign::Center,
        VerticalAlign::Middle,
    );
    draw_text_block(
        &mut image,
        &font,
        &format!("按 {key_hint} 或点击卡牌选择"),
        0.0,
        h * 0.86,
        width as f32,
        h * 0.04,
        h * 0.020,
        Rgba([160, 170, 185, 255]),
        HorizontalAlign::Center,
        VerticalAlign::Middle,
    );

    for (index, slot) in layout.slots.iter().enumerate() {
        let rect: PixelRect = slot.to_pixel(width, height);
        let center_x = rect.x as f32 + rect.width as f32 / 2.0;
        let card_width = rect.width as f32 * 1.25;
        let card_x0 = (center_x - card_width / 2.0).round() as i32;
        let card_x1 = (center_x + card_width / 2.0).round() as i32;
        let card_y0 = (rect.y as f32 - rect.height as f32 * 0.75).round() as i32;
        let card_y1 = (rect.y as f32 + rect.height as f32 * 3.4).round() as i32;
        fill_rect(
            &mut image,
            card_x0,
            card_y0,
            card_x1,
            card_y1,
            Rgba([24, 31, 46, 255]),
        );
        stroke_rect(
            &mut image,
            card_x0,
            card_y0,
            card_x1,
            card_y1,
            3,
            Rgba([198, 168, 96, 255]),
        );

        let name = names.get(index).copied().unwrap_or("");
        draw_text_block(
            &mut image,
            &font,
            name,
            rect.x as f32,
            rect.y as f32,
            rect.width as f32,
            rect.height as f32,
            h * 0.030,
            Rgba([245, 240, 225, 255]),
            HorizontalAlign::Center,
            VerticalAlign::Middle,
        );

        let description = SAMPLE_AUGMENT_DESCRIPTIONS
            .get(index % SAMPLE_AUGMENT_DESCRIPTIONS.len())
            .copied()
            .unwrap_or("");
        let desc_x = card_x0 as f32 + card_width * 0.08;
        let desc_y = rect.y as f32 + rect.height as f32 * 1.15;
        let desc_w = card_width * 0.84;
        let desc_h = (card_y1 as f32 - desc_y - rect.height as f32 * 0.25).max(1.0);
        draw_text_block(
            &mut image,
            &font,
            description,
            desc_x,
            desc_y,
            desc_w,
            desc_h,
            h * 0.017,
            Rgba([185, 195, 210, 255]),
            HorizontalAlign::Center,
            VerticalAlign::Top,
        );
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_1080p_and_ultrawide_screenshots_with_layout_slots() {
        let layout = LayoutConfig::default();
        for (width, height) in [(1920, 1080), (3440, 1440)] {
            let image = render_augment_screenshot(
                width,
                height,
                &SAMPLE_AUGMENT_NAMES,
                &layout,
            )
            .expect("render synthetic screenshot");
            assert_eq!(image.width(), width);
            assert_eq!(image.height(), height);
            // 每个槽位中心区域应出现非背景色的文字像素。
            for slot in &layout.slots {
                let rect = slot.to_pixel(width, height);
                let mut lit = 0usize;
                for y in rect.y..rect.y + rect.height {
                    for x in rect.x..rect.x + rect.width {
                        let pixel = image.get_pixel(x, y);
                        if pixel[0] > 100 || pixel[1] > 100 || pixel[2] > 100 {
                            lit += 1;
                        }
                    }
                }
                assert!(lit > 100, "{width}x{height} slot should contain rendered text");
            }
        }
    }
}
