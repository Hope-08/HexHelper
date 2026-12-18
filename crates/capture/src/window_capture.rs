use image::{imageops, RgbaImage};

use crate::dpi::enable_per_monitor_v2;
use crate::error::CaptureError;
use crate::frame::FrameCapturer;
use crate::window::{client_area_from_hwnd, find_lol_window, ClientArea};

/// 带游戏客户区物理屏幕坐标的截屏结果，用于双屏/窗口化精准对齐悬浮 HUD。
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub image: RgbaImage,
    pub client_area: ClientArea,
}

/// 外部窗口截屏器：使用 xcap（Windows Graphics Capture）只读截取 LOL 客户区。
pub struct XcapFrameCapturer;

impl XcapFrameCapturer {
    pub fn new() -> Result<Self, CaptureError> {
        enable_per_monitor_v2()?;
        Ok(Self)
    }

    pub fn capture_with_area(&self) -> Result<CapturedFrame, CaptureError> {
        enable_per_monitor_v2()?;
        let hwnd = find_lol_window()?;
        let area = client_area_from_hwnd(hwnd)?;
        let windows = xcap::Window::all()
            .map_err(|error| CaptureError::Window(format!("枚举窗口失败: {error}")))?;
        let target = windows
            .iter()
            .find(|window| {
                window
                    .id()
                    .map(|id| id as isize == hwnd)
                    .unwrap_or(false)
            })
            .or_else(|| {
                windows.iter().find(|window| {
                    window
                        .title()
                        .map(|title| {
                            title.contains("League of Legends") && !title.contains("Riot Client")
                        })
                        .unwrap_or(false)
                })
            })
            .ok_or_else(|| CaptureError::Window("未能定位可截屏的 LOL 窗口".to_string()))?;
        let full = target
            .capture_image()
            .map_err(|error| CaptureError::Window(format!("窗口截屏失败: {error}")))?;
        let image = crop_client_area(&full, &area)?;
        Ok(CapturedFrame {
            image,
            client_area: area,
        })
    }
}

impl FrameCapturer for XcapFrameCapturer {
    fn capture(&self) -> Result<RgbaImage, CaptureError> {
        Ok(self.capture_with_area()?.image)
    }
}

/// 计算画面中部区域 8x8 灰度缩略指纹（<1ms），用于后台守望跳过静止帧。
pub fn center_frame_signature(image: &RgbaImage) -> [u8; 64] {
    let mut sig = [0u8; 64];
    let w = image.width();
    let h = image.height();
    if w < 16 || h < 16 {
        return sig;
    }
    let x0 = w / 6;
    let y0 = h / 4;
    let rw = (w * 2 / 3).max(8);
    let rh = (h / 2).max(8);
    for gy in 0..8u32 {
        for gx in 0..8u32 {
            let px = (x0 + (gx * rw) / 8).min(w - 1);
            let py = (y0 + (gy * rh) / 8).min(h - 1);
            let p = image.get_pixel(px, py);
            sig[(gy * 8 + gx) as usize] =
                ((p[0] as u16 * 30 + p[1] as u16 * 59 + p[2] as u16 * 11) / 100) as u8;
        }
    }
    sig
}

pub fn signature_diff(a: &[u8; 64], b: &[u8; 64]) -> u32 {
    a.iter()
        .zip(b.iter())
        .map(|(&x, &y)| x.abs_diff(y) as u32)
        .sum()
}

/// 从整窗截屏中裁剪出客户区（兼容窗口边框与 DPI 缩放）。
pub fn crop_client_area(full: &RgbaImage, area: &ClientArea) -> Result<RgbaImage, CaptureError> {
    if area.window_width == 0 || area.window_height == 0 {
        return Err(CaptureError::Window("窗口尺寸为空".to_string()));
    }
    let (offset_x, offset_y) = area.client_offset();
    let scale_x = full.width() as f64 / area.window_width as f64;
    let scale_y = full.height() as f64 / area.window_height as f64;
    let crop_x = (offset_x.max(0) as f64 * scale_x).round() as i64;
    let crop_y = (offset_y.max(0) as f64 * scale_y).round() as i64;
    let crop_w = (area.width as f64 * scale_x).round() as i64;
    let crop_h = (area.height as f64 * scale_y).round() as i64;
    let crop_x = crop_x.clamp(0, full.width() as i64) as u32;
    let crop_y = crop_y.clamp(0, full.height() as i64) as u32;
    let crop_w = crop_w.clamp(0, (full.width() - crop_x) as i64) as u32;
    let crop_h = crop_h.clamp(0, (full.height() - crop_y) as i64) as u32;
    if crop_w == 0 || crop_h == 0 {
        return Err(CaptureError::Window(format!(
            "客户区裁剪区域为空 (offset {offset_x},{offset_y}; area {}x{})",
            area.width, area.height
        )));
    }
    Ok(imageops::crop_imm(full, crop_x, crop_y, crop_w, crop_h).to_image())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn crops_client_area_from_full_window_frame() {
        let full = RgbaImage::from_pixel(800, 600, Rgba([10, 20, 30, 255]));
        let area = ClientArea {
            screen_x: 108,
            screen_y: 131,
            width: 784,
            height: 529,
            window_x: 100,
            window_y: 100,
            window_width: 800,
            window_height: 600,
        };
        let cropped = crop_client_area(&full, &area).unwrap();
        assert_eq!(cropped.width(), 784);
        assert_eq!(cropped.height(), 529);
    }
}
