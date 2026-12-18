use std::collections::HashSet;
use std::path::Path;

use hexhelper_core::{resolve_augment, KnowledgeBundle, ResolvedAugment};
use image::RgbaImage;

use crate::det::OnnxOcrDetEngine;
use crate::error::CaptureError;
use crate::geo::{NormRect, PixelRect};
use crate::layout::LayoutConfig;
use crate::ocr::{OcrEngine, OcrLine};

#[derive(Debug, Clone, PartialEq)]
pub struct RecognizedSlot {
    pub slot: usize,
    pub text: String,
    pub confidence: f32,
    pub rect: PixelRect,
}

#[derive(Debug, Clone)]
pub struct MatchedSlot {
    pub slot: usize,
    pub raw_text: String,
    pub ocr_confidence: f32,
    pub resolved: Option<ResolvedAugment>,
}

/// 免校准全自动识别输出：包含匹配槽位、真实像素框及是否触发了 DET 自动学习。
#[derive(Debug, Clone)]
pub struct AutoRecognizeResult {
    pub slots: Vec<MatchedSlot>,
    pub rects: Vec<PixelRect>,
    pub used_det: bool,
    pub auto_learned: bool,
}

/// 按布局裁剪 3 个槽位并逐个调用 OCR 引擎。
pub fn recognize_layout(
    engine: &dyn OcrEngine,
    frame: &RgbaImage,
    layout: &LayoutConfig,
) -> Result<Vec<RecognizedSlot>, CaptureError> {
    layout.validate()?;
    let mut recognized = Vec::with_capacity(layout.slots.len());
    for (slot, norm) in layout.slots.iter().enumerate() {
        let rect = norm.to_pixel(frame.width(), frame.height());
        let crop = rect.crop_from(frame)?;
        let OcrLine { text, confidence } = engine.recognize(&crop)?;
        recognized.push(RecognizedSlot {
            slot,
            text,
            confidence,
            rect,
        });
    }
    Ok(recognized)
}

/// 在已截取的标题带小图上按布局裁剪 3 个槽位，返回框仍映射回整帧客户区坐标。
pub fn recognize_layout_band(
    engine: &dyn OcrEngine,
    band: &RgbaImage,
    origin_x: u32,
    origin_y: u32,
    frame_width: u32,
    frame_height: u32,
    layout: &LayoutConfig,
) -> Result<Vec<RecognizedSlot>, CaptureError> {
    layout.validate()?;
    let mut recognized = Vec::with_capacity(layout.slots.len());
    for (slot, norm) in layout.slots.iter().enumerate() {
        let full = norm.to_pixel(frame_width, frame_height);
        let local = PixelRect {
            x: full.x - origin_x,
            y: full.y - origin_y,
            width: full.width,
            height: full.height,
        };
        let crop = local.crop_from(band)?;
        let OcrLine { text, confidence } = engine.recognize(&crop)?;
        recognized.push(RecognizedSlot {
            slot,
            text,
            confidence,
            rect: full,
        });
    }
    Ok(recognized)
}

/// 把整帧自动识别结果统一转换为带坐标的识别槽位，供后续组装推荐复用。
pub fn recognized_from_auto(result: &AutoRecognizeResult) -> Vec<RecognizedSlot> {
    result
        .slots
        .iter()
        .zip(result.rects.iter())
        .map(|(slot, rect)| RecognizedSlot {
            slot: slot.slot,
            text: slot.raw_text.clone(),
            confidence: slot.ocr_confidence,
            rect: *rect,
        })
        .collect()
}

/// 将 OCR 文本通过编辑距离/包含度模糊匹配到 knowledge_bundle 中的海克斯。
pub fn match_slots_to_bundle(
    bundle: &KnowledgeBundle,
    slots: &[RecognizedSlot],
) -> Vec<MatchedSlot> {
    slots
        .iter()
        .map(|slot| MatchedSlot {
            slot: slot.slot,
            raw_text: slot.text.trim().to_string(),
            ocr_confidence: slot.confidence,
            resolved: resolve_augment(bundle, &slot.text),
        })
        .collect()
}

fn unique_match_count(slots: &[MatchedSlot]) -> usize {
    let mut ids = HashSet::new();
    for slot in slots {
        if let Some(resolved) = &slot.resolved {
            ids.insert(resolved.id.as_str());
        }
    }
    ids.len()
}

/// 免校准混合识卡管线：先走快路径（默认/已学习比例），未 3/3 命中时自动用 DET+REC 扫描中部区域并自学习坐标。
pub fn recognize_auto(
    rec_engine: &dyn OcrEngine,
    det_engine: Option<&OnnxOcrDetEngine>,
    frame: &RgbaImage,
    layout_dir: &Path,
    bundle: &KnowledgeBundle,
) -> Result<AutoRecognizeResult, CaptureError> {
    let layout = LayoutConfig::load_for_resolution(layout_dir, frame.width(), frame.height())?;
    let layout_exists =
        crate::layout::layout_path(layout_dir, frame.width(), frame.height()).is_file();
    let fast_rec = recognize_layout(rec_engine, frame, &layout)?;
    let fast_slots = match_slots_to_bundle(bundle, &fast_rec);
    let fast_rects: Vec<PixelRect> = fast_rec.iter().map(|item| item.rect).collect();
    let fast_hits = unique_match_count(&fast_slots);

    if fast_hits >= 3 {
        return Ok(AutoRecognizeResult {
            slots: fast_slots,
            rects: fast_rects,
            used_det: false,
            auto_learned: false,
        });
    }

    let Some(det) = det_engine else {
        return Ok(AutoRecognizeResult {
            slots: fast_slots,
            rects: fast_rects,
            used_det: false,
            auto_learned: false,
        });
    };

    // 已学习布局后以快路径结果为准：普通对局画面每帧都跑 DET+逐框 REC 会持续占满 CPU，
    // 还可能在乱码文本凑齐 3 个模糊匹配时覆盖掉原本正确的布局。
    if layout_exists {
        return Ok(AutoRecognizeResult {
            slots: fast_slots,
            rects: fast_rects,
            used_det: false,
            auto_learned: false,
        });
    }

    let boxes = det.detect_center_boxes(frame)?;
    let min_h = ((frame.height() as f64) * 0.017).round().max(16.0) as u32;
    let max_h = ((frame.height() as f64) * 0.05).round().max(32.0) as u32;
    let mut candidates: Vec<PixelRect> = boxes
        .into_iter()
        .filter(|rect| {
            rect.height >= min_h
                && rect.height <= max_h
                && rect.width >= rect.height
                && rect.width <= rect.height * 10
        })
        .collect();
    // 海克斯标题位于画面约 40% 高度：优先识别标题带内候选框并限制 REC 次数，控制首帧学习耗时。
    let title_band = frame.height() as f64 * 0.405;
    candidates.sort_by(|a, b| {
        let ca = (a.y as f64 + a.height as f64 / 2.0 - title_band).abs();
        let cb = (b.y as f64 + b.height as f64 / 2.0 - title_band).abs();
        ca.total_cmp(&cb)
    });
    candidates.truncate(16);

    struct DetHit {
        rect: PixelRect,
        raw_text: String,
        ocr_confidence: f32,
        resolved: ResolvedAugment,
    }

    let mut det_hits: Vec<DetHit> = Vec::new();
    for rect in candidates {
        let Ok(crop) = rect.crop_from(frame) else {
            continue;
        };
        let Ok(line) = rec_engine.recognize(&crop) else {
            continue;
        };
        let trimmed = line.text.trim();
        let char_len = trimmed.chars().count();
        if char_len < 2 || char_len > 14 {
            continue;
        }
        let Some(resolved) = resolve_augment(bundle, trimmed) else {
            continue;
        };
        if resolved.match_score < 0.72 {
            continue;
        }
        if let Some(existing) = det_hits
            .iter_mut()
            .find(|item| item.resolved.id == resolved.id)
        {
            if resolved.match_score > existing.resolved.match_score {
                *existing = DetHit {
                    rect,
                    raw_text: trimmed.to_string(),
                    ocr_confidence: line.confidence,
                    resolved,
                };
            }
        } else {
            det_hits.push(DetHit {
                rect,
                raw_text: trimmed.to_string(),
                ocr_confidence: line.confidence,
                resolved,
            });
        }
    }

    if det_hits.len() <= fast_hits {
        return Ok(AutoRecognizeResult {
            slots: fast_slots,
            rects: fast_rects,
            used_det: true,
            auto_learned: false,
        });
    }

    // 保留置信度最高的最多 3 个海克斯标题框，并按画面左 -> 中 -> 右排序。
    det_hits.sort_by(|a, b| {
        b.resolved
            .match_score
            .total_cmp(&a.resolved.match_score)
            .then_with(|| b.ocr_confidence.total_cmp(&a.ocr_confidence))
    });
    det_hits.truncate(3);
    det_hits.sort_by_key(|item| item.rect.x);

    let mut auto_learned = false;
    if det_hits.len() == 3 {
        let min_y = det_hits.iter().map(|h| h.rect.y).min().unwrap_or(0);
        let max_y = det_hits.iter().map(|h| h.rect.y).max().unwrap_or(0);
        let max_spread = ((frame.height() as f64) * 0.14).round() as u32;
        if max_y.saturating_sub(min_y) <= max_spread {
            let fw = frame.width() as f64;
            let fh = frame.height() as f64;
            // 以检测到的标题中心定位槽位，但采用固定宽松裁剪框：避免按单次卡名长度保存的窄框
            // 在换一批更长卡名时被裁断，导致每次三选一都退化到 DET 重扫并反复改写布局。
            let slot_w = (fh * 0.22).min(fw);
            let slot_h = (fh * 0.05).min(fh);
            let learned = LayoutConfig {
                slots: det_hits
                    .iter()
                    .map(|hit| {
                        let title_cx = hit.rect.x as f64 + hit.rect.width as f64 / 2.0;
                        let title_cy = hit.rect.y as f64 + hit.rect.height as f64 / 2.0;
                        let x0 = (title_cx - slot_w / 2.0).clamp(0.0, (fw - slot_w).max(0.0));
                        let y0 = (title_cy - slot_h / 2.0).clamp(0.0, (fh - slot_h).max(0.0));
                        NormRect {
                            dx: (x0 - fw / 2.0) / fh,
                            dy: (y0 - fh / 2.0) / fh,
                            w: slot_w / fh,
                            h: slot_h / fh,
                        }
                    })
                    .collect(),
            };
            if learned.validate().is_ok()
                && learned
                    .save_for_resolution(layout_dir, frame.width(), frame.height())
                    .is_ok()
            {
                auto_learned = true;
            }
        }
    }

    let rects: Vec<PixelRect> = det_hits.iter().map(|item| item.rect).collect();
    let slots: Vec<MatchedSlot> = det_hits
        .into_iter()
        .enumerate()
        .map(|(slot, item)| MatchedSlot {
            slot,
            raw_text: item.raw_text,
            ocr_confidence: item.ocr_confidence,
            resolved: Some(item.resolved),
        })
        .collect();

    Ok(AutoRecognizeResult {
        slots,
        rects,
        used_det: true,
        auto_learned,
    })
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, VecDeque};
    use std::path::PathBuf;
    use std::sync::Mutex;

    use hexhelper_core::{AugmentInfo, BundleMeta};
    use image::RgbaImage;

    use super::*;
    use crate::ocr::{OcrEngine, OcrLine};
    use crate::synthetic::{render_augment_screenshot, SAMPLE_AUGMENT_NAMES};

    struct FakeEngine {
        lines: Mutex<VecDeque<(String, f32)>>,
    }

    impl OcrEngine for FakeEngine {
        fn recognize(&self, _image: &RgbaImage) -> Result<OcrLine, CaptureError> {
            let (text, confidence) = self
                .lines
                .lock()
                .unwrap()
                .pop_front()
                .expect("enough fake OCR lines");
            Ok(OcrLine { text, confidence })
        }
    }

    fn test_bundle() -> KnowledgeBundle {
        let mut augments = BTreeMap::new();
        for (id, name, rarity) in [
            ("1388", "无限循环往复", "prismatic"),
            ("1048", "珠光护手", "prismatic"),
            ("1030", "尤里卡", "prismatic"),
            ("1068", "循环往复", "gold"),
        ] {
            augments.insert(
                id.to_string(),
                AugmentInfo {
                    id: id.to_string(),
                    name: name.to_string(),
                    rarity: rarity.to_string(),
                    description: String::new(),
                    icon_path: String::new(),
                },
            );
        }
        KnowledgeBundle {
            meta: BundleMeta {
                patch: "test".to_string(),
                seq: 1,
                snapshot_at: None,
                source_path: "test".to_string(),
                hero_count: 0,
                augment_count: augments.len(),
                described_augment_count: 0,
            },
            heroes: BTreeMap::new(),
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            augments,
            hero_augments: BTreeMap::new(),
            top_hero_augments: BTreeMap::new(),
        }
    }

    #[test]
    fn recognizes_three_slots_with_layout_crops_and_matches_bundle() {
        let frame = RgbaImage::from_pixel(1920, 1080, image::Rgba([0, 0, 0, 255]));
        let engine = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                (" 无限循环往复！ ".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("\u{3000}尤里卡".to_string(), 0.8),
            ])),
        };
        let layout = LayoutConfig::default();
        let slots = recognize_layout(&engine, &frame, &layout).unwrap();
        assert_eq!(slots.len(), 3);
        assert_eq!(
            slots[0].rect,
            PixelRect {
                x: 582,
                y: 508,
                width: 216,
                height: 65
            }
        );
        let matched = match_slots_to_bundle(&test_bundle(), &slots);
        let names: Vec<String> = matched
            .iter()
            .map(|slot| slot.resolved.as_ref().expect("resolved").name.clone())
            .collect();
        assert_eq!(names, vec!["无限循环往复", "珠光护手", "尤里卡"]);
        assert_eq!(matched[0].raw_text, "无限循环往复！");
    }

    #[test]
    fn rec_and_det_engines_share_single_ort_environment() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/models/ocr");
        let model = dir.join(crate::ocr::OCR_MODEL_FILE);
        let det = dir.join(crate::ocr::OCR_DET_MODEL_FILE);
        let dict = dir.join(crate::ocr::OCR_DICT_FILE);
        if !model.exists() || !det.exists() || !dict.exists() {
            eprintln!(
                "跳过 ONNX REC/DET 共存测试：未找到 {} / {} / {}（先运行 cargo run -p hex-cli -- download-ocr）",
                model.display(),
                det.display(),
                dict.display()
            );
            return;
        }
        let _rec = crate::ocr::OnnxOcrEngine::from_paths(&model, &dict)
            .expect("load OCR engine");
        let _det = crate::det::OnnxOcrDetEngine::from_path(&det)
            .expect("load DET engine sharing the same ORT environment");
    }

    #[test]
    fn onnx_ocr_recognizes_synthetic_1080p_and_21_9_screenshots() {
        let model = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/models/ocr/ch_PP-OCRv4_rec_infer.onnx");
        let dict = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/models/ocr/ppocr_keys_v1.txt");
        if !model.exists() || !dict.exists() {
            eprintln!(
                "跳过真实 ONNX OCR 测试：未找到 {} 或 {}（先运行 cargo run -p hex-cli -- download-ocr）",
                model.display(),
                dict.display()
            );
            return;
        }
        let engine = crate::ocr::OnnxOcrEngine::from_paths(&model, &dict)
            .expect("load OCR engine");
        let bundle = test_bundle();
        let layout = LayoutConfig::default();
        for (width, height) in [(1920, 1080), (3440, 1440)] {
            let image = render_augment_screenshot(width, height, &SAMPLE_AUGMENT_NAMES, &layout)
                .expect("render screenshot");
            let slots = recognize_layout(&engine, &image, &layout).expect("recognize layout");
            assert_eq!(slots.len(), 3);
            let matched = match_slots_to_bundle(&bundle, &slots);
            for (index, expected) in SAMPLE_AUGMENT_NAMES.iter().enumerate() {
                let slot = &matched[index];
                let resolved = slot.resolved.as_ref().unwrap_or_else(|| {
                    panic!(
                        "{width}x{height} slot {} OCR='{}' 未匹配到 {expected}",
                        index + 1,
                        slot.raw_text
                    )
                });
                assert_eq!(
                    resolved.name, *expected,
                    "{width}x{height} slot {} OCR='{}'",
                    index + 1,
                    slot.raw_text
                );
            }

            // 标题带小图裁剪后识别结果与整帧坐标必须保持一致。
            let band = layout.band_bounds(width, height, 0.06).expect("band bounds");
            let band_image = band.crop_from(&image).expect("crop band");
            let band_slots = recognize_layout_band(
                &engine, &band_image, band.x, band.y, width, height, &layout,
            )
            .expect("recognize layout band");
            let band_matched = match_slots_to_bundle(&bundle, &band_slots);
            for (index, expected) in SAMPLE_AUGMENT_NAMES.iter().enumerate() {
                let resolved = band_matched[index].resolved.as_ref().unwrap_or_else(|| {
                    panic!(
                        "{width}x{height} band slot {} OCR='{}' 未匹配到 {expected}",
                        index + 1,
                        band_matched[index].raw_text
                    )
                });
                assert_eq!(resolved.name, *expected);
                assert_eq!(band_slots[index].rect, layout.slots[index].to_pixel(width, height));
            }
        }
    }
}
