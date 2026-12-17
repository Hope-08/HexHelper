use std::path::Path;

use image::RgbaImage;

use crate::error::CaptureError;

/// 外部窗口截屏抽象（只读屏幕/窗口画面，不接触游戏进程内存）。
pub trait FrameCapturer: Send + Sync {
    fn capture(&self) -> Result<RgbaImage, CaptureError>;
}

pub fn load_image(path: &Path) -> Result<RgbaImage, CaptureError> {
    let image = image::open(path).map_err(|error| CaptureError::Image(format!(
        "{}: {error}",
        path.display()
    )))?;
    Ok(image.to_rgba8())
}

pub fn save_png(path: &Path, image: &RgbaImage) -> Result<(), CaptureError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|source| CaptureError::ImageIo {
                path: parent.display().to_string(),
                source,
            })?;
        }
    }
    image.save(path).map_err(|error| CaptureError::Image(format!(
        "{}: {error}",
        path.display()
    )))
}
