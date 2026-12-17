use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CaptureError;
use crate::geo::NormRect;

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
}
