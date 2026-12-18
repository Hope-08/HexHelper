use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CaptureError;
use crate::geo::{NormRect, PixelRect};

pub const DEFAULT_LAYOUT_DIR: &str = "data";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayoutConfig {
    pub slots: Vec<NormRect>,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        Self {
            slots: vec![
                NormRect::new(-0.35, -0.03, 0.20, 0.06),
                NormRect::new(-0.10, -0.03, 0.20, 0.06),
                NormRect::new(0.15, -0.03, 0.20, 0.06),
            ],
        }
    }
}

pub fn layout_file_name(width: u32, height: u32) -> String {
    format!("layout_{width}x{height}.json")
}

pub fn layout_path(dir: &Path, width: u32, height: u32) -> PathBuf {
    dir.join(layout_file_name(width, height))
}

impl LayoutConfig {
    pub fn validate(&self) -> Result<(), CaptureError> {
        if self.slots.len() != 3 {
            return Err(CaptureError::InvalidLayout(format!(
                "海克斯三选一布局应包含 3 个槽位，实际为 {}",
                self.slots.len()
            )));
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.w <= 0.0 || slot.h <= 0.0 || !slot.w.is_finite() || !slot.h.is_finite() {
                return Err(CaptureError::InvalidLayout(format!(
                    "槽位 {index} 的宽高必须为正有限数: w={}, h={}",
                    slot.w, slot.h
                )));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self, CaptureError> {
        let text = std::fs::read_to_string(path).map_err(|source| CaptureError::LayoutIo {
            path: path.display().to_string(),
            source,
        })?;
        let layout: LayoutConfig =
            serde_json::from_str(&text).map_err(|source| CaptureError::LayoutJson {
                path: path.display().to_string(),
                source,
            })?;
        layout.validate()?;
        Ok(layout)
    }

    pub fn save(&self, path: &Path) -> Result<(), CaptureError> {
        self.validate()?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).map_err(|source| CaptureError::LayoutIo {
                    path: parent.display().to_string(),
                    source,
                })?;
            }
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| CaptureError::InvalidLayout(format!("序列化布局失败: {error}")))?;
        std::fs::write(path, format!("{text}\n")).map_err(|source| CaptureError::LayoutIo {
            path: path.display().to_string(),
            source,
        })
    }

    /// 读取 `layout_{W}x{H}.json`，缺失时回退默认中心锚点比例。
    pub fn load_for_resolution(
        dir: &Path,
        width: u32,
        height: u32,
    ) -> Result<Self, CaptureError> {
        let path = layout_path(dir, width, height);
        if path.exists() {
            Self::load(&path)
        } else {
            Ok(Self::default())
        }
    }

    pub fn save_for_resolution(
        &self,
        dir: &Path,
        width: u32,
        height: u32,
    ) -> Result<PathBuf, CaptureError> {
        let path = layout_path(dir, width, height);
        self.save(&path)?;
        Ok(path)
    }

    /// 由三个槽位外接矩形并外扩 margin（相对画面高度）得到标题带裁剪区域。
    pub fn band_bounds(
        &self,
        frame_width: u32,
        frame_height: u32,
        margin: f64,
    ) -> Option<PixelRect> {
        if self.slots.is_empty() || frame_width == 0 || frame_height == 0 {
            return None;
        }
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        for slot in &self.slots {
            let rect = slot.to_pixel(frame_width, frame_height);
            min_x = min_x.min(rect.x);
            min_y = min_y.min(rect.y);
            max_x = max_x.max(rect.x.saturating_add(rect.width));
            max_y = max_y.max(rect.y.saturating_add(rect.height));
        }
        let margin_px = (frame_height as f64 * margin.max(0.0)).round() as u32;
        let x0 = min_x.saturating_sub(margin_px);
        let y0 = min_y.saturating_sub(margin_px);
        let x1 = max_x.saturating_add(margin_px).min(frame_width);
        let y1 = max_y.saturating_add(margin_px).min(frame_height);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        Some(PixelRect {
            x: x0,
            y: y0,
            width: x1 - x0,
            height: y1 - y0,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_resolution_layout_file() {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-layout-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let layout = LayoutConfig {
            slots: vec![
                NormRect::new(-0.4, 0.0, 0.25, 0.08),
                NormRect::new(0.0, -0.05, 0.25, 0.08),
                NormRect::new(0.4, 0.05, 0.25, 0.08),
            ],
        };
        let path = layout
            .save_for_resolution(&dir, 3440, 1440)
            .expect("save layout");
        assert_eq!(path.file_name().unwrap().to_str().unwrap(), "layout_3440x1440.json");
        let loaded = LayoutConfig::load_for_resolution(&dir, 3440, 1440).unwrap();
        assert_eq!(loaded, layout);
        assert_eq!(
            LayoutConfig::load(&path).unwrap(),
            layout
        );

        let missing = LayoutConfig::load_for_resolution(&dir, 1920, 1080).unwrap();
        assert_eq!(missing, LayoutConfig::default());
        assert_eq!(missing.slots.len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_layout_with_wrong_slot_count() {
        let layout = LayoutConfig {
            slots: vec![NormRect::new(0.0, 0.0, 0.2, 0.05)],
        };
        assert!(matches!(
            layout.validate(),
            Err(CaptureError::InvalidLayout(_))
        ));
    }

    #[test]
    fn band_bounds_covers_all_slots_with_margin_and_clamps_to_frame() {
        let layout = LayoutConfig::default();
        let band = layout.band_bounds(2560, 1440, 0.06).expect("band");
        // 默认三槽位横向 776..1784，纵向 677..763；外扩 0.06*1440=86
        assert_eq!(
            band,
            PixelRect {
                x: 690,
                y: 591,
                width: 1180,
                height: 258
            }
        );
        let edge = LayoutConfig {
            slots: vec![
                NormRect::new(-4.5, -4.5, 0.2, 0.05),
                NormRect::new(0.0, 0.0, 0.2, 0.05),
                NormRect::new(4.5, 4.5, 0.2, 0.05),
            ],
        };
        let clamped = edge.band_bounds(1920, 1080, 0.06).expect("clamped band");
        assert_eq!(clamped, PixelRect { x: 0, y: 0, width: 1920, height: 1080 });
    }
}
