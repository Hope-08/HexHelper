use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CaptureError;
use crate::geo::{NormRect, PixelRect};

pub const DEFAULT_LAYOUT_DIR: &str = "data";
/// 相邻槽位中心节距相对中位节距允许的最大偏差；超宽屏允许大节距，不设固定上限。
const MAX_CENTER_SPACING_DEVIATION: f64 = 0.15;
/// 槽宽不应明显大于节距，避免相邻槽裁剪重叠。
const MAX_SLOT_WIDTH_TO_PITCH: f64 = 1.05;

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
        if !matches!(self.slots.len(), 3 | 4) {
            return Err(CaptureError::InvalidLayout(format!(
                "海克斯选卡布局应包含 3 或 4 个槽位，实际为 {}",
                self.slots.len()
            )));
        }
        for (index, slot) in self.slots.iter().enumerate() {
            if !slot.dx.is_finite()
                || !slot.dy.is_finite()
                || !slot.w.is_finite()
                || !slot.h.is_finite()
                || slot.w <= 0.0
                || slot.h <= 0.0
            {
                return Err(CaptureError::InvalidLayout(format!(
                    "槽位 {index} 的坐标与宽高必须为有限数且宽高为正: dx={}, dy={}, w={}, h={}",
                    slot.dx, slot.dy, slot.w, slot.h
                )));
            }
        }
        Ok(())
    }

    /// 按槽位中心等距拟合，在 3 槽与 4 槽布局之间互相推导。
    /// 新赛季四选一与常规三选一保持同一卡片节距与组中心，因此可以由已学习布局直接换算。
    /// 要求相邻中心节距基本一致（偏差 <= 15%）且槽宽不超过节距的 1.05 倍，避免非等距/重叠布局被放大。
    pub fn with_slot_count(&self, count: usize) -> Option<Self> {
        if !matches!(count, 3 | 4) || !matches!(self.slots.len(), 3 | 4) {
            return None;
        }
        let mut sorted: Vec<&NormRect> = self.slots.iter().collect();
        sorted.sort_by(|a, b| (a.dx + a.w / 2.0).total_cmp(&(b.dx + b.w / 2.0)));
        let centers: Vec<f64> = sorted
            .iter()
            .map(|slot| slot.dx + slot.w / 2.0)
            .collect();
        let gaps: Vec<f64> = centers.windows(2).map(|pair| pair[1] - pair[0]).collect();
        if gaps.is_empty() || gaps.iter().any(|gap| !gap.is_finite() || *gap <= 0.0) {
            return None;
        }
        let mut sorted_gaps = gaps.clone();
        sorted_gaps.sort_by(|a, b| a.total_cmp(b));
        let middle = sorted_gaps.len() / 2;
        let median_gap = if sorted_gaps.len() % 2 == 0 {
            (sorted_gaps[middle - 1] + sorted_gaps[middle]) / 2.0
        } else {
            sorted_gaps[middle]
        };
        if gaps
            .iter()
            .any(|gap| (gap - median_gap).abs() > median_gap * MAX_CENTER_SPACING_DEVIATION)
        {
            return None;
        }
        if self.slots.len() == count {
            return Some(self.clone());
        }
        let group_center = centers.iter().sum::<f64>() / centers.len() as f64;
        let pitch = (centers[centers.len() - 1] - centers[0])
            / (centers.len() - 1) as f64;
        if !pitch.is_finite() || pitch <= 0.0 {
            return None;
        }
        let w = sorted.iter().map(|slot| slot.w).sum::<f64>() / sorted.len() as f64;
        if !w.is_finite() || w <= 0.0 || w > pitch * MAX_SLOT_WIDTH_TO_PITCH {
            return None;
        }
        let h = sorted.iter().map(|slot| slot.h).sum::<f64>() / sorted.len() as f64;
        let dy = sorted.iter().map(|slot| slot.dy).sum::<f64>() / sorted.len() as f64;
        let slots = (0..count)
            .map(|index| {
                let offset = (index as f64 - (count as f64 - 1.0) / 2.0) * pitch;
                let dx = group_center + offset - w / 2.0;
                NormRect::new(dx, dy, w, h)
            })
            .collect();
        let layout = Self { slots };
        layout.validate().ok()?;
        Some(layout)
    }

    /// 返回当前布局与另一种槽位数（3/4 卡）候选布局，供门禁按画面证据选择。
    pub fn offer_layouts(&self) -> Vec<Self> {
        let mut layouts = vec![self.clone()];
        let alternate = if self.slots.len() == 3 { 4 } else { 3 };
        if let Some(other) = self.with_slot_count(alternate) {
            if other != *self {
                layouts.push(other);
            }
        }
        layouts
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

    /// 由当前槽位外接矩形并外扩 margin（相对画面高度）得到标题带裁剪区域。
    pub fn band_bounds(
        &self,
        frame_width: u32,
        frame_height: u32,
        margin: f64,
    ) -> Option<PixelRect> {
        slots_band_bounds(&self.slots, frame_width, frame_height, margin)
    }

    /// 标题带同时容纳 3/4 槽候选布局，避免四选一卡片超出已学习三槽布局的裁剪范围。
    pub fn offer_band_bounds(
        &self,
        frame_width: u32,
        frame_height: u32,
        margin: f64,
    ) -> Option<PixelRect> {
        let mut slots = Vec::new();
        for layout in self.offer_layouts() {
            slots.extend(layout.slots);
        }
        slots_band_bounds(&slots, frame_width, frame_height, margin)
    }
}

fn slots_band_bounds(
    slots: &[NormRect],
    frame_width: u32,
    frame_height: u32,
    margin: f64,
) -> Option<PixelRect> {
    if slots.is_empty() || frame_width == 0 || frame_height == 0 {
        return None;
    }
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for slot in slots {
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
    fn accepts_four_slot_layout_and_derives_three_four_card_variants() {
        let three = LayoutConfig::default();
        let four = three.with_slot_count(4).expect("derive four slots");
        assert_eq!(four.slots.len(), 4);
        four.validate().expect("four-slot layout valid");
        let centers: Vec<f64> = four
            .slots
            .iter()
            .map(|slot| slot.dx + slot.w / 2.0)
            .collect();
        assert!((centers[1] - centers[0] - 0.25).abs() < 1e-9);
        assert!((centers[2] - centers[1] - 0.25).abs() < 1e-9);
        assert!((centers[3] - centers[2] - 0.25).abs() < 1e-9);

        let back = four.with_slot_count(3).expect("derive three slots");
        assert_eq!(back.slots.len(), 3);
        for (actual, expected) in back.slots.iter().zip(three.slots.iter()) {
            assert!((actual.dx - expected.dx).abs() < 1e-9);
            assert!((actual.dy - expected.dy).abs() < 1e-9);
            assert!((actual.w - expected.w).abs() < 1e-9);
        }
        assert_eq!(three.offer_layouts().len(), 2);
        assert_eq!(four.offer_layouts().len(), 2);

        let offer_band = three.offer_band_bounds(1920, 1080, 0.06).expect("offer band");
        let three_band = three.band_bounds(1920, 1080, 0.06).expect("three band");
        assert!(offer_band.x < three_band.x);
        assert!(offer_band.width > three_band.width);
    }

    #[test]
    fn rejects_non_equidistant_or_overlapping_layouts_and_allows_ultrawide_pitch() {
        // 相邻间距 0.30 / 0.50，中位 0.40，偏差 25% > 15%：拒绝推导四槽布局。
        let uneven = LayoutConfig {
            slots: vec![
                NormRect::new(-0.40, -0.03, 0.20, 0.06),
                NormRect::new(-0.10, -0.03, 0.20, 0.06),
                NormRect::new(0.40, -0.03, 0.20, 0.06),
            ],
        };
        assert!(uneven.with_slot_count(4).is_none());
        assert_eq!(uneven.offer_layouts().len(), 1);

        // 21:9/超宽屏真实节距可达 0.45H+，不应被固定 0.35H 上限卡死。
        let ultrawide = LayoutConfig {
            slots: vec![
                NormRect::new(-0.56, -0.03, 0.20, 0.06),
                NormRect::new(-0.10, -0.03, 0.20, 0.06),
                NormRect::new(0.36, -0.03, 0.20, 0.06),
            ],
        };
        let four = ultrawide.with_slot_count(4).expect("ultrawide pitch should derive");
        let centers: Vec<f64> = four
            .slots
            .iter()
            .map(|slot| slot.dx + slot.w / 2.0)
            .collect();
        for pair in centers.windows(2) {
            assert!((pair[1] - pair[0] - 0.46).abs() < 1e-9);
        }

        // 槽宽 0.20 > 节距 0.15 * 1.05：相邻槽重叠，拒绝推导。
        let overlapping = LayoutConfig {
            slots: vec![
                NormRect::new(-0.25, -0.03, 0.20, 0.06),
                NormRect::new(-0.10, -0.03, 0.20, 0.06),
                NormRect::new(0.05, -0.03, 0.20, 0.06),
            ],
        };
        assert!(overlapping.with_slot_count(4).is_none());
    }

    #[test]
    fn rejects_non_finite_slot_coordinates() {
        let layout = LayoutConfig {
            slots: vec![
                NormRect::new(f64::NAN, 0.0, 0.2, 0.05),
                NormRect::new(0.0, 0.0, 0.2, 0.05),
                NormRect::new(0.2, 0.0, 0.2, 0.05),
            ],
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
