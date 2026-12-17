use hexhelper_capture::{LayoutConfig, NormRect};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq)]
pub struct PixelBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// 校准视图像素框（相对图像自然像素）→ 中心锚点 × 高度基准 NormRect。
/// 与 `NormRect::to_pixel` 互逆：x = W/2 + dx*H，y = H/2 + dy*H，w = w_norm*H，h = h_norm*H。
pub fn pixel_box_to_norm(
    rect: PixelBox,
    frame_width: u32,
    frame_height: u32,
) -> Result<NormRect, String> {
    if frame_width == 0 || frame_height == 0 {
        return Err("校准帧尺寸不能为 0".to_string());
    }
    if !rect.x.is_finite() || !rect.y.is_finite() || !rect.w.is_finite() || !rect.h.is_finite() {
        return Err("校准框坐标必须是有限数值".to_string());
    }
    if rect.w <= 0.0 || rect.h <= 0.0 {
        return Err(format!("校准框宽高必须为正数: {}x{}", rect.w, rect.h));
    }
    let height = frame_height as f64;
    let dx = (rect.x - frame_width as f64 / 2.0) / height;
    let dy = (rect.y - frame_height as f64 / 2.0) / height;
    Ok(NormRect::new(dx, dy, rect.w / height, rect.h / height))
}

pub fn boxes_to_layout(
    boxes: &[PixelBox],
    frame_width: u32,
    frame_height: u32,
) -> Result<LayoutConfig, String> {
    if boxes.len() != 3 {
        return Err(format!("海克斯三选一布局应包含 3 个槽位，实际为 {}", boxes.len()));
    }
    let mut slots = Vec::with_capacity(3);
    for (index, rect) in boxes.iter().enumerate() {
        let slot = pixel_box_to_norm(*rect, frame_width, frame_height)
            .map_err(|error| format!("槽位 {} 无效: {error}", index + 1))?;
        slots.push(slot);
    }
    let layout = LayoutConfig { slots };
    layout.validate().map_err(|error| error.to_string())?;
    Ok(layout)
}

/// NormRect → 像素框（用于默认布局回填与测试）。
pub fn norm_to_pixel_box(slot: NormRect, frame_width: u32, frame_height: u32) -> PixelBox {
    let rect = slot.to_pixel(frame_width, frame_height);
    PixelBox {
        x: rect.x as f64,
        y: rect.y as f64,
        w: rect.width as f64,
        h: rect.height as f64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(left: f64, right: f64, epsilon: f64) {
        assert!(
            (left - right).abs() < epsilon,
            "expected {right}, got {left}"
        );
    }

    #[test]
    fn converts_pixel_boxes_to_center_anchor_height_norm() {
        let norm = pixel_box_to_norm(
            PixelBox {
                x: 582.0,
                y: 508.0,
                w: 216.0,
                h: 65.0,
            },
            1920,
            1080,
        )
        .unwrap();
        approx(norm.dx, (582.0 - 960.0) / 1080.0, 1e-12);
        approx(norm.dy, (508.0 - 540.0) / 1080.0, 1e-12);
        approx(norm.w, 0.2, 1e-12);
        approx(norm.h, 65.0 / 1080.0, 1e-12);
        assert!(norm.dx < 0.0 && norm.dy < 0.0);

        let ultrawide = pixel_box_to_norm(
            PixelBox {
                x: 1216.0,
                y: 677.0,
                w: 288.0,
                h: 86.0,
            },
            3440,
            1440,
        )
        .unwrap();
        approx(ultrawide.dx, -0.35, 1e-12);
        approx(ultrawide.dy, -43.0 / 1440.0, 1e-12);
        approx(ultrawide.w, 0.2, 1e-12);
        approx(ultrawide.h, 86.0 / 1440.0, 1e-12);
    }

    #[test]
    fn round_trips_layout_and_saves_resolution_file() {
        let boxes = [
            PixelBox { x: 500.0, y: 500.0, w: 200.0, h: 60.0 },
            PixelBox { x: 800.0, y: 510.0, w: 210.0, h: 64.0 },
            PixelBox { x: 1120.0, y: 495.0, w: 220.0, h: 62.0 },
        ];
        let layout = boxes_to_layout(&boxes, 1920, 1080).unwrap();
        assert_eq!(layout.slots.len(), 3);

        for (original, slot) in boxes.iter().zip(layout.slots.iter()) {
            let back = norm_to_pixel_box(*slot, 1920, 1080);
            assert!((back.x - original.x).abs() <= 1.0);
            assert!((back.y - original.y).abs() <= 1.0);
            assert!((back.w - original.w).abs() <= 1.0);
            assert!((back.h - original.h).abs() <= 1.0);
        }

        let dir = std::env::temp_dir().join(format!(
            "hexhelper-calibration-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let path = layout.save_for_resolution(&dir, 1920, 1080).unwrap();
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), "layout_1920x1080.json");
        let loaded = LayoutConfig::load_for_resolution(&dir, 1920, 1080).unwrap();
        assert_eq!(loaded.slots.len(), layout.slots.len());
        for (actual, expected) in loaded.slots.iter().zip(layout.slots.iter()) {
            approx(actual.dx, expected.dx, 1e-12);
            approx(actual.dy, expected.dy, 1e-12);
            approx(actual.w, expected.w, 1e-12);
            approx(actual.h, expected.h, 1e-12);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_wrong_slot_count_and_invalid_boxes() {
        assert!(boxes_to_layout(&[], 1920, 1080).is_err());
        assert!(boxes_to_layout(
            &[PixelBox { x: 0.0, y: 0.0, w: 0.0, h: 10.0 }; 3],
            1920,
            1080
        )
        .is_err());
        assert!(pixel_box_to_norm(
            PixelBox { x: f64::NAN, y: 0.0, w: 10.0, h: 10.0 },
            1920,
            1080
        )
        .is_err());
    }
}
