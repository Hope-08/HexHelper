use image::{imageops, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::error::CaptureError;

/// 中心锚点 × 高度基准归一化坐标。
/// 像素坐标：x = W / 2 + dx * H，y = H / 2 + dy * H，w = w * H，h = h * H。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormRect {
    pub dx: f64,
    pub dy: f64,
    pub w: f64,
    pub h: f64,
}

impl NormRect {
    pub const fn new(dx: f64, dy: f64, w: f64, h: f64) -> Self {
        Self { dx, dy, w, h }
    }

    pub fn to_pixel(&self, frame_width: u32, frame_height: u32) -> PixelRect {
        let height = frame_height as f64;
        let x = (frame_width as f64 / 2.0 + self.dx * height).round();
        let y = (frame_height as f64 / 2.0 + self.dy * height).round();
        let width = (self.w * height).round().max(0.0);
        let height_px = (self.h * height).round().max(0.0);

        let x = x.clamp(0.0, frame_width as f64) as u32;
        let y = y.clamp(0.0, frame_height as f64) as u32;
        let width = width.min((frame_width - x) as f64) as u32;
        let height_px = height_px.min((frame_height - y) as f64) as u32;
        PixelRect {
            x,
            y,
            width,
            height: height_px,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn crop_from(&self, image: &RgbaImage) -> Result<RgbaImage, CaptureError> {
        if self.width == 0 || self.height == 0 {
            return Err(CaptureError::InvalidCrop(format!(
                "裁剪区域为空: {}x{}",
                self.width, self.height
            )));
        }
        if self.x + self.width > image.width() || self.y + self.height > image.height() {
            return Err(CaptureError::InvalidCrop(format!(
                "裁剪区域 ({},{} {}x{}) 超出图像 {}x{}",
                self.x,
                self.y,
                self.width,
                self.height,
                image.width(),
                image.height()
            )));
        }
        Ok(imageops::crop_imm(image, self.x, self.y, self.width, self.height).to_image())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_anchor_height_normalized_crops_across_resolutions() {
        let rect = NormRect::new(-0.35, -0.03, 0.20, 0.06);
        assert_eq!(
            rect.to_pixel(1920, 1080),
            PixelRect {
                x: 582,
                y: 508,
                width: 216,
                height: 65
            }
        );
        assert_eq!(
            rect.to_pixel(2560, 1440),
            PixelRect {
                x: 776,
                y: 677,
                width: 288,
                height: 86
            }
        );
        assert_eq!(
            rect.to_pixel(3440, 1440),
            PixelRect {
                x: 1216,
                y: 677,
                width: 288,
                height: 86
            }
        );
        assert_eq!(
            rect.to_pixel(2560, 1600),
            PixelRect {
                x: 720,
                y: 752,
                width: 320,
                height: 96
            }
        );
    }

    #[test]
    fn center_anchor_tracks_screen_center_for_all_aspect_ratios() {
        let centered = NormRect::new(-0.1, 0.0, 0.2, 0.1);
        for (w, h) in [(1920, 1080), (2560, 1440), (3440, 1440), (2560, 1600)] {
            let pixel = centered.to_pixel(w, h);
            let expected_x = (w as f64 / 2.0 - 0.1 * h as f64).round() as u32;
            assert_eq!(pixel.x, expected_x, "width {w} height {h}");
            assert_eq!(pixel.y, h / 2, "width {w} height {h}");
            let center_x = pixel.x as f64 + pixel.width as f64 / 2.0;
            let expected_center = w as f64 / 2.0;
            assert!((center_x - expected_center).abs() <= 1.0);
        }
    }

    #[test]
    fn crop_clamps_to_frame_bounds() {
        let rect = NormRect::new(5.0, 5.0, 0.5, 0.5);
        let pixel = rect.to_pixel(1920, 1080);
        assert_eq!(pixel.x, 1920);
        assert_eq!(pixel.y, 1080);
        assert_eq!(pixel.width, 0);
        assert_eq!(pixel.height, 0);
    }
}
