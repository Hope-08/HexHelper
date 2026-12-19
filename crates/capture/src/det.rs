use std::collections::VecDeque;
use std::path::Path;
use std::sync::Mutex;

use image::{imageops, RgbaImage};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use crate::error::CaptureError;
use crate::geo::PixelRect;
use crate::ocr::shared_ort_env;

const DET_MAX_SIDE: u32 = 768;
const DET_BIN_THRESHOLD: f32 = 0.30;
const DET_BOX_THRESHOLD: f32 = 0.45;
const DET_MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const DET_STD: [f32; 3] = [0.229, 0.224, 0.225];

/// 本地 PP-OCRv4 文本检测模型（DBNet）：在任意分辨率下定位候选海克斯标题像素框。
pub struct OnnxOcrDetEngine {
    _environment: Environment,
    session: Mutex<Session>,
    input_name: String,
}

impl OnnxOcrDetEngine {
    pub fn from_path(model_path: &Path) -> Result<Self, CaptureError> {
        if !model_path.exists() {
            return Err(CaptureError::OcrModelMissing {
                path: model_path.display().to_string(),
            });
        }
        let environment = shared_ort_env()?.clone();
        let mut builder = Session::builder(&environment)
            .map_err(|error| CaptureError::Ocr(format!("创建 DET 会话失败: {error}")))?
            .with_intra_threads(1)
            .map_err(|error| CaptureError::Ocr(format!("设置 DET 单线程推理失败: {error}")))?
            .with_inter_threads(1)
            .map_err(|error| CaptureError::Ocr(format!("设置 DET 单线程调度失败: {error}")))?;
        let session = builder
            .commit_from_file(model_path)
            .map_err(|error| CaptureError::Ocr(format!("加载 DET 模型失败: {error}")))?;
        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .unwrap_or_else(|| "x".to_string());
        Ok(Self {
            _environment: environment,
            session: Mutex::new(session),
            input_name,
        })
    }

    /// 在整帧画面中部安全区域检测文本框，返回映射回原图坐标系的像素矩形列表。
    pub fn detect_center_boxes(&self, frame: &RgbaImage) -> Result<Vec<PixelRect>, CaptureError> {
        if frame.width() < 64 || frame.height() < 64 {
            return Ok(Vec::new());
        }
        // 海克斯三选一/四选一卡片位于画面中部（水平 12%..88%，垂直 18%..80%）。
        let roi_x = (frame.width() as f64 * 0.12).round() as u32;
        let roi_y = (frame.height() as f64 * 0.18).round() as u32;
        let roi_w = ((frame.width() as f64 * 0.76).round() as u32).min(frame.width() - roi_x);
        let roi_h = ((frame.height() as f64 * 0.62).round() as u32).min(frame.height() - roi_y);
        if roi_w < 32 || roi_h < 32 {
            return Ok(Vec::new());
        }
        let roi = imageops::crop_imm(frame, roi_x, roi_y, roi_w, roi_h).to_image();
        let local_boxes = self.detect_in_image(&roi)?;
        let mapped = local_boxes
            .into_iter()
            .map(|rect| PixelRect {
                x: (rect.x + roi_x).min(frame.width().saturating_sub(1)),
                y: (rect.y + roi_y).min(frame.height().saturating_sub(1)),
                width: rect
                    .width
                    .min(frame.width().saturating_sub(rect.x + roi_x)),
                height: rect
                    .height
                    .min(frame.height().saturating_sub(rect.y + roi_y)),
            })
            .filter(|rect| rect.width >= 16 && rect.height >= 10)
            .collect();
        Ok(mapped)
    }

    pub fn detect_in_image(&self, image: &RgbaImage) -> Result<Vec<PixelRect>, CaptureError> {
        let orig_w = image.width();
        let orig_h = image.height();
        if orig_w == 0 || orig_h == 0 {
            return Ok(Vec::new());
        }
        let max_dim = orig_w.max(orig_h);
        let ratio = if max_dim > DET_MAX_SIDE {
            DET_MAX_SIDE as f64 / max_dim as f64
        } else {
            1.0
        };
        let target_w = (((orig_w as f64 * ratio) / 32.0).round() as u32 * 32).max(32);
        let target_h = (((orig_h as f64 * ratio) / 32.0).round() as u32 * 32).max(32);
        let resized = imageops::resize(image, target_w, target_h, imageops::FilterType::Triangle);

        let w = target_w as usize;
        let h = target_h as usize;
        let stride = w * h;
        let mut data = vec![0.0f32; 3 * stride];
        for (x, y, pixel) in resized.enumerate_pixels() {
            let idx = y as usize * w + x as usize;
            for c in 0..3 {
                data[c * stride + idx] = (pixel[c] as f32 / 255.0 - DET_MEAN[c]) / DET_STD[c];
            }
        }

        let tensor = TensorRef::from_array_view((vec![1usize, 3, h, w], data.as_slice()))
            .map_err(|error| CaptureError::Ocr(format!("构建 DET 输入张量失败: {error}")))?;
        let mut session = self
            .session
            .lock()
            .map_err(|_| CaptureError::Ocr("DET 会话锁已损坏".to_string()))?;
        let outputs = session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|error| CaptureError::Ocr(format!("ONNX DET 推理失败: {error}")))?;
        let (shape, probs) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|error| CaptureError::Ocr(format!("读取 DET 输出张量失败: {error}")))?;
        if shape.len() < 4 {
            return Err(CaptureError::Ocr(format!("DET 输出维度异常: {shape:?}")));
        }
        let map_h = shape[shape.len() - 2].max(0) as usize;
        let map_w = shape[shape.len() - 1].max(0) as usize;
        if map_h == 0 || map_w == 0 || probs.len() < map_h * map_w {
            return Ok(Vec::new());
        }

        Ok(extract_boxes_from_prob_map(
            probs, map_w, map_h, orig_w, orig_h,
        ))
    }
}

/// 从 DBNet 概率图中用 8-连通域提取文本区域并做轻量 unclip 外扩。
pub fn extract_boxes_from_prob_map(
    probs: &[f32],
    map_w: usize,
    map_h: usize,
    orig_w: u32,
    orig_h: u32,
) -> Vec<PixelRect> {
    let mut visited = vec![false; map_w * map_h];
    let mut queue = VecDeque::new();
    let mut boxes = Vec::new();
    let scale_x = orig_w as f64 / map_w as f64;
    let scale_y = orig_h as f64 / map_h as f64;

    for y in 0..map_h {
        for x in 0..map_w {
            let start = y * map_w + x;
            if visited[start] || probs[start] < DET_BIN_THRESHOLD {
                continue;
            }
            visited[start] = true;
            queue.push_back((x, y));
            let mut min_x = x;
            let mut max_x = x;
            let mut min_y = y;
            let mut max_y = y;
            let mut score_sum = 0.0f32;
            let mut count = 0usize;

            while let Some((cx, cy)) = queue.pop_front() {
                score_sum += probs[cy * map_w + cx];
                count += 1;
                if cx < min_x {
                    min_x = cx;
                }
                if cx > max_x {
                    max_x = cx;
                }
                if cy < min_y {
                    min_y = cy;
                }
                if cy > max_y {
                    max_y = cy;
                }

                let y0 = cy.saturating_sub(1);
                let y1 = (cy + 1).min(map_h - 1);
                let x0 = cx.saturating_sub(1);
                let x1 = (cx + 1).min(map_w - 1);
                for ny in y0..=y1 {
                    for nx in x0..=x1 {
                        let nidx = ny * map_w + nx;
                        if !visited[nidx] && probs[nidx] >= DET_BIN_THRESHOLD {
                            visited[nidx] = true;
                            queue.push_back((nx, ny));
                        }
                    }
                }
            }

            if count < 10 {
                continue;
            }
            let mean_score = score_sum / count as f32;
            if mean_score < DET_BOX_THRESHOLD {
                continue;
            }
            let bw = (max_x - min_x + 1) as f64;
            let bh = (max_y - min_y + 1) as f64;
            if bw < 3.0 || bh < 2.0 {
                continue;
            }

            // DBNet 收缩核外扩还原文字边界
            let pad_x = (bh * 0.42).max(2.0);
            let pad_y = (bh * 0.32).max(2.0);
            let rx0 = ((min_x as f64 - pad_x).max(0.0) * scale_x).floor() as u32;
            let ry0 = ((min_y as f64 - pad_y).max(0.0) * scale_y).floor() as u32;
            let rx1 = (((max_x as f64 + 1.0 + pad_x) * scale_x).ceil() as u32).min(orig_w);
            let ry1 = (((max_y as f64 + 1.0 + pad_y) * scale_y).ceil() as u32).min(orig_h);
            if rx1 > rx0 + 8 && ry1 > ry0 + 6 {
                boxes.push(PixelRect {
                    x: rx0,
                    y: ry0,
                    width: rx1 - rx0,
                    height: ry1 - ry0,
                });
            }
        }
    }

    boxes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_multiple_text_boxes_from_synthetic_prob_map() {
        let map_w = 64;
        let map_h = 32;
        let mut probs = vec![0.0f32; map_w * map_h];
        for y in 10..15 {
            for x in 6..22 {
                probs[y * map_w + x] = 0.85;
            }
            for x in 36..54 {
                probs[y * map_w + x] = 0.9;
            }
        }
        let mut boxes = extract_boxes_from_prob_map(&probs, map_w, map_h, 640, 320);
        boxes.sort_by_key(|rect| rect.x);
        assert_eq!(boxes.len(), 2);
        assert!(boxes[0].x < 80 && boxes[0].width > 140);
        assert!(boxes[1].x > 300 && boxes[1].width > 160);
    }
}
