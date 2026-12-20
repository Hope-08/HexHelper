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

/// 反色重试仅针对偏亮卡面（银/白/棱彩）；暗底卡首轮失败不做无谓反色。
const INVERT_RETRY_MIN_MEDIAN_LUMA: u8 = 115;
/// 反色后的第二结果必须达到最低置信度，且综合评分优于首轮结果才会采用。
const INVERT_RETRY_MIN_CONFIDENCE: f32 = 0.55;
const MAX_LEARNED_CENTER_SPACING_DEVIATION: f64 = 0.15;
const LEARNED_SLOT_WIDTH_MAX_HEIGHT_RATIO: f64 = 0.22;
const LEARNED_SLOT_WIDTH_PITCH_RATIO: f64 = 0.85;

fn pixel_luma(pixel: &image::Rgba<u8>) -> u8 {
    ((pixel[0] as u16 * 30 + pixel[1] as u16 * 59 + pixel[2] as u16 * 11) / 100) as u8
}

fn median_luma(image: &RgbaImage) -> u8 {
    let w = image.width();
    let h = image.height();
    if w == 0 || h == 0 {
        return 0;
    }
    let mut histogram = [0u32; 256];
    for pixel in image.pixels() {
        histogram[pixel_luma(pixel) as usize] += 1;
    }
    let total = w as u64 * h as u64;
    let half = (total / 2) as u32;
    let mut cumulative = 0u32;
    for (luma, &amount) in histogram.iter().enumerate() {
        cumulative = cumulative.saturating_add(amount);
        if cumulative > half {
            return luma as u8;
        }
    }
    0
}

fn ocr_quality_score(text: &str, confidence: f32) -> f32 {
    text.trim().chars().count() as f32 * confidence.max(0.0)
}

fn invert_image(crop: &RgbaImage) -> RgbaImage {
    let mut inverted = crop.clone();
    for pixel in inverted.pixels_mut() {
        pixel[0] = 255 - pixel[0];
        pixel[1] = 255 - pixel[1];
        pixel[2] = 255 - pixel[2];
    }
    inverted
}

fn recognize_slot_crop(
    engine: &dyn OcrEngine,
    crop: &RgbaImage,
) -> Result<OcrLine, CaptureError> {
    let first = engine.recognize(crop)?;
    if first.text.trim().chars().count() >= 2 {
        return Ok(first);
    }
    if median_luma(crop) < INVERT_RETRY_MIN_MEDIAN_LUMA {
        return Ok(first);
    }
    // 银色/棱彩卡片存在亮底暗字或强高光，常规识别为空/单字时反转极性问题再试一次。
    let inverted = invert_image(crop);
    let second = engine.recognize(&inverted)?;
    if second.confidence >= INVERT_RETRY_MIN_CONFIDENCE
        && ocr_quality_score(&second.text, second.confidence)
            > ocr_quality_score(&first.text, first.confidence)
    {
        Ok(second)
    } else {
        Ok(first)
    }
}

/// 同时参考正色/反色识别结果并按候选库匹配程度择优：
/// 标题裁图可能带有噪声前缀或单字误识别，正色结果无法匹配时用反色结果补正。
fn recognize_slot_crop_with_bundle(
    engine: &dyn OcrEngine,
    crop: &RgbaImage,
    bundle: &KnowledgeBundle,
) -> Result<OcrLine, CaptureError> {
    let first = engine.recognize(crop)?;
    let first_score = resolve_augment(bundle, &first.text).map(|item| item.match_score);
    if first_score.is_some_and(|score| score >= 0.90) {
        return Ok(first);
    }
    let first_len = first.text.trim().chars().count();
    let try_invert = (first_len >= 2 && first.confidence >= 0.5)
        || (first_score.is_none() && median_luma(crop) >= INVERT_RETRY_MIN_MEDIAN_LUMA);
    if !try_invert {
        return Ok(first);
    }
    let second = engine.recognize(&invert_image(crop))?;
    if second.confidence < INVERT_RETRY_MIN_CONFIDENCE {
        return Ok(first);
    }
    let second_score = resolve_augment(bundle, &second.text).map(|item| item.match_score);
    let prefer_second = match (first_score, second_score) {
        (_, Some(second)) if first_score.is_none_or(|first| second > first + 1e-6) => true,
        (Some(_), None) => false,
        _ => {
            ocr_quality_score(&second.text, second.confidence)
                > ocr_quality_score(&first.text, first.confidence)
        }
    };
    if prefer_second {
        Ok(second)
    } else {
        Ok(first)
    }
}

fn recognize_slot_crop_optional_bundle(
    engine: &dyn OcrEngine,
    crop: &RgbaImage,
    bundle: Option<&KnowledgeBundle>,
) -> Result<OcrLine, CaptureError> {
    match bundle {
        Some(bundle) => recognize_slot_crop_with_bundle(engine, crop, bundle),
        None => recognize_slot_crop(engine, crop),
    }
}

fn recognize_layout_inner(
    engine: &dyn OcrEngine,
    frame: &RgbaImage,
    layout: &LayoutConfig,
    bundle: Option<&KnowledgeBundle>,
) -> Result<Vec<RecognizedSlot>, CaptureError> {
    layout.validate()?;
    let mut recognized = Vec::with_capacity(layout.slots.len());
    for (slot, norm) in layout.slots.iter().enumerate() {
        let rect = norm.to_pixel(frame.width(), frame.height());
        let crop = rect.crop_from(frame)?;
        let OcrLine { text, confidence } =
            recognize_slot_crop_optional_bundle(engine, &crop, bundle)?;
        recognized.push(RecognizedSlot {
            slot,
            text,
            confidence,
            rect,
        });
    }
    Ok(recognized)
}

/// 按布局裁剪 3/4 个槽位并逐个调用 OCR 引擎。
pub fn recognize_layout(
    engine: &dyn OcrEngine,
    frame: &RgbaImage,
    layout: &LayoutConfig,
) -> Result<Vec<RecognizedSlot>, CaptureError> {
    recognize_layout_inner(engine, frame, layout, None)
}

fn recognize_layout_band_inner(
    engine: &dyn OcrEngine,
    band: &RgbaImage,
    origin_x: u32,
    origin_y: u32,
    frame_width: u32,
    frame_height: u32,
    layout: &LayoutConfig,
    bundle: Option<&KnowledgeBundle>,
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
        let OcrLine { text, confidence } =
            recognize_slot_crop_optional_bundle(engine, &crop, bundle)?;
        recognized.push(RecognizedSlot {
            slot,
            text,
            confidence,
            rect: full,
        });
    }
    Ok(recognized)
}

/// 在已截取的标题带小图上按布局裁剪 3/4 个槽位，返回框仍映射回整帧客户区坐标。
pub fn recognize_layout_band(
    engine: &dyn OcrEngine,
    band: &RgbaImage,
    origin_x: u32,
    origin_y: u32,
    frame_width: u32,
    frame_height: u32,
    layout: &LayoutConfig,
) -> Result<Vec<RecognizedSlot>, CaptureError> {
    recognize_layout_band_inner(
        engine,
        band,
        origin_x,
        origin_y,
        frame_width,
        frame_height,
        layout,
        None,
    )
}

/// 在标题带上按 3/4 槽候选布局识别，优先尝试上次成功的槽数；
/// 若当前布局未全部命中，则继续尝试另一槽数布局并选匹配更好的结果。
pub fn recognize_offer_band(
    engine: &dyn OcrEngine,
    band: &RgbaImage,
    origin_x: u32,
    origin_y: u32,
    frame_width: u32,
    frame_height: u32,
    base_layout: &LayoutConfig,
    bundle: &KnowledgeBundle,
    preferred_slot_count: Option<usize>,
) -> Result<Vec<RecognizedSlot>, CaptureError> {
    let mut layouts = base_layout.offer_layouts();
    if let Some(preferred) = preferred_slot_count {
        if let Some(index) = layouts
            .iter()
            .position(|layout| layout.slots.len() == preferred)
        {
            if index > 0 {
                let layout = layouts.remove(index);
                layouts.insert(0, layout);
            }
        }
    }
    let mut best: Option<(usize, Vec<RecognizedSlot>)> = None;
    for layout in layouts {
        let recognized = recognize_layout_band_inner(
            engine,
            band,
            origin_x,
            origin_y,
            frame_width,
            frame_height,
            &layout,
            Some(bundle),
        )?;
        let matched = match_slots_to_bundle(bundle, &recognized);
        let hits = unique_match_count(&matched);
        if hits >= layout.slots.len() {
            return Ok(recognized);
        }
        if best.as_ref().is_none_or(|(best_hits, _)| hits > *best_hits) {
            best = Some((hits, recognized));
        }
    }
    Ok(best.map(|(_, recognized)| recognized).unwrap_or_default())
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

/// 按 DET 标题中心学习 3/4 槽布局：校验相邻中心等距，槽宽同时受 0.22H 与实际节距 0.85 倍约束。
fn learn_layout_from_centers(
    centers: &[(f64, f64)],
    frame_width: u32,
    frame_height: u32,
) -> Option<LayoutConfig> {
    if !matches!(centers.len(), 3 | 4) || frame_width == 0 || frame_height == 0 {
        return None;
    }
    let mut points = centers.to_vec();
    points.sort_by(|a, b| a.0.total_cmp(&b.0));
    let gaps: Vec<f64> = points.windows(2).map(|pair| pair[1].0 - pair[0].0).collect();
    if gaps.iter().any(|gap| !gap.is_finite() || *gap <= 0.0) {
        return None;
    }
    let mut sorted_gaps = gaps.clone();
    sorted_gaps.sort_by(|a, b| a.total_cmp(b));
    let middle = sorted_gaps.len() / 2;
    let median_pitch = if sorted_gaps.len() % 2 == 0 {
        (sorted_gaps[middle - 1] + sorted_gaps[middle]) / 2.0
    } else {
        sorted_gaps[middle]
    };
    if gaps.iter().any(|gap| {
        (gap - median_pitch).abs() > median_pitch * MAX_LEARNED_CENTER_SPACING_DEVIATION
    }) {
        return None;
    }
    let fw = frame_width as f64;
    let fh = frame_height as f64;
    let slot_w = (fh * LEARNED_SLOT_WIDTH_MAX_HEIGHT_RATIO)
        .min(median_pitch * LEARNED_SLOT_WIDTH_PITCH_RATIO)
        .min(fw);
    let slot_h = (fh * 0.05).min(fh);
    if slot_w <= 0.0 || slot_h <= 0.0 {
        return None;
    }
    let slots = points
        .iter()
        .map(|&(title_cx, title_cy)| {
            let x0 = (title_cx - slot_w / 2.0).clamp(0.0, (fw - slot_w).max(0.0));
            let y0 = (title_cy - slot_h / 2.0).clamp(0.0, (fh - slot_h).max(0.0));
            NormRect {
                dx: (x0 - fw / 2.0) / fh,
                dy: (y0 - fh / 2.0) / fh,
                w: slot_w / fh,
                h: slot_h / fh,
            }
        })
        .collect();
    let layout = LayoutConfig { slots };
    layout.validate().ok()?;
    Some(layout)
}

/// 免校准混合识卡管线：先尝试默认/已学习布局及其 3/4 槽候选，未全部命中时自动用 DET+REC 扫描中部区域并自学习坐标。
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
    let mut fast_slots = Vec::new();
    let mut fast_rects = Vec::new();
    let mut fast_hits = 0usize;
    for candidate in layout.offer_layouts() {
        let rec = recognize_layout_inner(rec_engine, frame, &candidate, Some(bundle))?;
        let slots = match_slots_to_bundle(bundle, &rec);
        let rects: Vec<PixelRect> = rec.iter().map(|item| item.rect).collect();
        let hits = unique_match_count(&slots);
        if hits >= candidate.slots.len() {
            let mut auto_learned = false;
            if !layout_exists {
                // 首次在无布局文件时快路径全命中，立即落盘该候选布局，避免后续一直走整帧 DET 路径。
                match candidate.save_for_resolution(layout_dir, frame.width(), frame.height()) {
                    Ok(_) => auto_learned = true,
                    Err(error) => tracing::debug!("快路径识别布局保存失败: {error}"),
                }
            }
            return Ok(AutoRecognizeResult {
                slots,
                rects,
                used_det: false,
                auto_learned,
            });
        }
        if hits > fast_hits {
            fast_slots = slots;
            fast_rects = rects;
            fast_hits = hits;
        }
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
    // 还可能在乱码文本凑齐模糊匹配时覆盖掉原本正确的布局。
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
        let Ok(line) = recognize_slot_crop_with_bundle(rec_engine, &crop, bundle) else {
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

    // 保留置信度最高的最多 4 个海克斯标题框，并按画面左 -> 右排序。
    det_hits.sort_by(|a, b| {
        b.resolved
            .match_score
            .total_cmp(&a.resolved.match_score)
            .then_with(|| b.ocr_confidence.total_cmp(&a.ocr_confidence))
    });
    det_hits.truncate(4);
    det_hits.sort_by_key(|item| item.rect.x);

    let mut auto_learned = false;
    if matches!(det_hits.len(), 3 | 4) {
        let min_y = det_hits.iter().map(|h| h.rect.y).min().unwrap_or(0);
        let max_y = det_hits.iter().map(|h| h.rect.y).max().unwrap_or(0);
        let max_spread = ((frame.height() as f64) * 0.14).round() as u32;
        if max_y.saturating_sub(min_y) <= max_spread {
            let centers: Vec<(f64, f64)> = det_hits
                .iter()
                .map(|hit| {
                    (
                        hit.rect.x as f64 + hit.rect.width as f64 / 2.0,
                        hit.rect.y as f64 + hit.rect.height as f64 / 2.0,
                    )
                })
                .collect();
            match learn_layout_from_centers(&centers, frame.width(), frame.height()) {
                Some(learned)
                    if learned
                        .save_for_resolution(layout_dir, frame.width(), frame.height())
                        .is_ok() =>
                {
                    auto_learned = true;
                }
                Some(_) => tracing::debug!("DET 学习布局保存失败"),
                None => tracing::debug!("DET 检测到的标题中心间距不一致，拒绝学习布局"),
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
    use std::sync::atomic::{AtomicUsize, Ordering};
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

    struct CountingEngine {
        lines: Mutex<VecDeque<(String, f32)>>,
        calls: AtomicUsize,
    }

    impl CountingEngine {
        fn new(lines: &[(&str, f32)]) -> Self {
            Self {
                lines: Mutex::new(
                    lines
                        .iter()
                        .map(|&(text, confidence)| (text.to_string(), confidence))
                        .collect(),
                ),
                calls: AtomicUsize::new(0),
            }
        }

        fn call_count(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    impl OcrEngine for CountingEngine {
        fn recognize(&self, _image: &RgbaImage) -> Result<OcrLine, CaptureError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let (text, confidence) = self
                .lines
                .lock()
                .unwrap()
                .pop_front()
                .expect("enough fake OCR lines");
            Ok(OcrLine { text, confidence })
        }
    }

    fn temp_layout_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-pipeline-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn test_bundle() -> KnowledgeBundle {
        let mut augments = BTreeMap::new();
        for (id, name, rarity) in [
            ("1388", "无限循环往复", "prismatic"),
            ("1048", "珠光护手", "prismatic"),
            ("1030", "尤里卡", "prismatic"),
            ("1068", "循环往复", "gold"),
            ("1069", "小丑学院", "prismatic"),
            ("1401", "生机迸发", "gold"),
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
                item_ranking_version: hexhelper_core::ITEM_RANKING_VERSION,
            },
            heroes: BTreeMap::new(),
            items: BTreeMap::new(),
            item_icons: BTreeMap::new(),
            hero_top_items: BTreeMap::new(),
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
    fn recognizes_four_slots_with_layout_crops_and_matches_bundle() {
        let frame = RgbaImage::from_pixel(1920, 1080, image::Rgba([0, 0, 0, 255]));
        let engine = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                ("无限循环往复".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("尤里卡".to_string(), 0.9),
                ("小丑学院".to_string(), 0.88),
            ])),
        };
        let layout = LayoutConfig::default()
            .with_slot_count(4)
            .expect("derive four slots");
        let slots = recognize_layout(&engine, &frame, &layout).unwrap();
        assert_eq!(slots.len(), 4);
        assert_eq!(slots[3].rect, layout.slots[3].to_pixel(1920, 1080));
        let matched = match_slots_to_bundle(&test_bundle(), &slots);
        let names: Vec<String> = matched
            .iter()
            .map(|slot| slot.resolved.as_ref().expect("resolved").name.clone())
            .collect();
        assert_eq!(names, vec!["无限循环往复", "珠光护手", "尤里卡", "小丑学院"]);
    }

    #[test]
    fn offer_band_falls_back_from_three_to_four_slot_layout_and_prefers_last_slot_count() {
        let frame = RgbaImage::from_pixel(1920, 1080, image::Rgba([0, 0, 0, 255]));
        let layout = LayoutConfig::default();
        let bundle = test_bundle();

        let fallback_engine = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                ("甲乙丙".to_string(), 0.2),
                ("甲乙丙".to_string(), 0.2),
                ("甲乙丙".to_string(), 0.2),
                ("无限循环往复".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("尤里卡".to_string(), 0.9),
                ("小丑学院".to_string(), 0.88),
            ])),
        };
        let recognized = recognize_offer_band(
            &fallback_engine,
            &frame,
            0,
            0,
            1920,
            1080,
            &layout,
            &bundle,
            None,
        )
        .unwrap();
        assert_eq!(recognized.len(), 4);
        let names: Vec<String> = match_slots_to_bundle(&bundle, &recognized)
            .into_iter()
            .filter_map(|slot| slot.resolved.map(|resolved| resolved.name))
            .collect();
        assert_eq!(names, vec!["无限循环往复", "珠光护手", "尤里卡", "小丑学院"]);

        let preferred_engine = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                ("无限循环往复".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("尤里卡".to_string(), 0.9),
                ("小丑学院".to_string(), 0.88),
            ])),
        };
        let preferred = recognize_offer_band(
            &preferred_engine,
            &frame,
            0,
            0,
            1920,
            1080,
            &layout,
            &bundle,
            Some(4),
        )
        .unwrap();
        assert_eq!(preferred.len(), 4);
    }

    #[test]
    fn auto_fast_path_saves_layout_once_and_respects_existing_file() {
        let frame = RgbaImage::from_pixel(1920, 1080, image::Rgba([0, 0, 0, 255]));
        let bundle = test_bundle();

        let dir = temp_layout_dir("fast-save-3");
        let engine = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                ("无限循环往复".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("尤里卡".to_string(), 0.9),
            ])),
        };
        let auto = recognize_auto(&engine, None, &frame, &dir, &bundle).unwrap();
        assert!(!auto.used_det);
        assert!(auto.auto_learned, "首次快路径全命中应落盘布局");
        let path = crate::layout::layout_path(&dir, 1920, 1080);
        assert!(path.is_file());
        let saved = LayoutConfig::load(&path).unwrap();
        assert_eq!(saved.slots.len(), 3);
        let before = std::fs::read_to_string(&path).unwrap();

        let engine_again = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                ("无限循环往复".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("尤里卡".to_string(), 0.9),
            ])),
        };
        let second = recognize_auto(&engine_again, None, &frame, &dir, &bundle).unwrap();
        assert!(!second.auto_learned, "已有布局文件不应再次覆盖");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(&dir);

        let dir_four = temp_layout_dir("fast-save-4");
        let engine_four = FakeEngine {
            lines: Mutex::new(VecDeque::from([
                ("甲乙丙".to_string(), 0.2),
                ("甲乙丙".to_string(), 0.2),
                ("甲乙丙".to_string(), 0.2),
                ("无限循环往复".to_string(), 0.99),
                ("珠光护手".to_string(), 0.95),
                ("尤里卡".to_string(), 0.9),
                ("小丑学院".to_string(), 0.88),
            ])),
        };
        let auto_four = recognize_auto(&engine_four, None, &frame, &dir_four, &bundle).unwrap();
        assert!(auto_four.auto_learned);
        assert_eq!(auto_four.slots.len(), 4);
        let saved_four =
            LayoutConfig::load(&crate::layout::layout_path(&dir_four, 1920, 1080)).unwrap();
        assert_eq!(saved_four.slots.len(), 4);
        let _ = std::fs::remove_dir_all(&dir_four);
    }

    #[test]
    fn inverted_retry_requires_bright_crop_confidence_and_better_score() {
        let bright = RgbaImage::from_pixel(64, 32, image::Rgba([220, 220, 220, 255]));
        let dark = RgbaImage::from_pixel(64, 32, image::Rgba([18, 18, 18, 255]));

        let dark_engine = CountingEngine::new(&[("", 0.9)]);
        let line = recognize_slot_crop(&dark_engine, &dark).unwrap();
        assert_eq!(dark_engine.call_count(), 1, "暗底卡不应触发反色重试");
        assert_eq!(line.text, "");

        let retry_engine = CountingEngine::new(&[("", 0.2), ("珠光护手", 0.9)]);
        let line = recognize_slot_crop(&retry_engine, &bright).unwrap();
        assert_eq!(retry_engine.call_count(), 2);
        assert_eq!(line.text, "珠光护手");

        let low_conf_engine = CountingEngine::new(&[("甲", 0.9), ("乙丙丁", 0.5)]);
        let line = recognize_slot_crop(&low_conf_engine, &bright).unwrap();
        assert_eq!(low_conf_engine.call_count(), 2);
        assert_eq!(line.text, "甲", "第二结果置信度不足时应保留首轮结果");

        let lower_score_engine = CountingEngine::new(&[("甲", 0.9), ("乙", 0.6)]);
        let line = recognize_slot_crop(&lower_score_engine, &bright).unwrap();
        assert_eq!(lower_score_engine.call_count(), 2);
        assert_eq!(line.text, "甲", "第二结果字符数×置信度不占优时应保留首轮结果");

        let enough_first_engine = CountingEngine::new(&[("珠光", 0.8)]);
        let line = recognize_slot_crop(&enough_first_engine, &bright).unwrap();
        assert_eq!(enough_first_engine.call_count(), 1);
        assert_eq!(line.text, "珠光");
    }

    #[test]
    fn bundle_aware_ocr_prefers_inverted_candidate_when_normal_is_noisy() {
        let bundle = test_bundle();
        let dark = RgbaImage::from_pixel(120, 40, image::Rgba([18, 18, 18, 255]));

        let noisy_engine = CountingEngine::new(&[("廣生机进发", 0.83), ("生机进发", 1.0)]);
        let line = recognize_slot_crop_with_bundle(&noisy_engine, &dark, &bundle).unwrap();
        assert_eq!(noisy_engine.call_count(), 2);
        assert_eq!(line.text, "生机进发");
        let resolved = resolve_augment(&bundle, &line.text).expect("resolved");
        assert_eq!(resolved.name, "生机迸发");

        let exact_engine = CountingEngine::new(&[("珠光护手", 0.99)]);
        let line = recognize_slot_crop_with_bundle(&exact_engine, &dark, &bundle).unwrap();
        assert_eq!(exact_engine.call_count(), 1, "强命中时不应多做一次反色推理");
        assert_eq!(line.text, "珠光护手");
    }

    #[test]
    fn bright_crop_retries_inversion_when_low_confidence_result_is_unmatched() {
        let bundle = test_bundle();
        let bright = RgbaImage::from_pixel(120, 40, image::Rgba([232, 236, 242, 255]));
        let engine = CountingEngine::new(&[("广生机进发", 0.45), ("生机进发", 1.0)]);
        let line = recognize_slot_crop_with_bundle(&engine, &bright, &bundle).unwrap();
        assert_eq!(engine.call_count(), 2);
        assert_eq!(line.text, "生机进发");
    }

    #[test]
    fn learned_layout_requires_equidistant_centers_and_caps_width_by_pitch() {
        let normal = learn_layout_from_centers(
            &[(660.0, 540.0), (860.0, 540.0), (1060.0, 540.0)],
            1920,
            1080,
        )
        .expect("equidistant narrow centers should learn");
        let first_rect = normal.slots[0].to_pixel(1920, 1080);
        assert_eq!(first_rect.width, 170, "槽宽应取 min(0.22H, 0.85*200)");

        let ultrawide = learn_layout_from_centers(
            &[(880.0, 720.0), (1528.0, 720.0), (2176.0, 720.0)],
            3440,
            1440,
        )
        .expect("ultrawide pitch should learn");
        let wide_rect = ultrawide.slots[0].to_pixel(3440, 1440);
        assert_eq!(wide_rect.width, 317, "0.45H 节距下槽宽仍应取 0.22H 上限");

        assert!(learn_layout_from_centers(
            &[(600.0, 540.0), (820.0, 540.0), (1120.0, 540.0)],
            1920,
            1080,
        )
        .is_none());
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

        let four = layout.with_slot_count(4).expect("derive four slots");
        let names = ["无限循环往复", "珠光护手", "尤里卡", "小丑学院"];
        let image = render_augment_screenshot(1920, 1080, &names, &four)
            .expect("render four-card screenshot");
        let slots = recognize_layout(&engine, &image, &four).expect("recognize four cards");
        let matched = match_slots_to_bundle(&bundle, &slots);
        for (index, expected) in names.iter().enumerate() {
            let resolved = matched[index].resolved.as_ref().unwrap_or_else(|| {
                panic!(
                    "four-card slot {} OCR='{}' 未匹配到 {expected}",
                    index + 1,
                    matched[index].raw_text
                )
            });
            assert_eq!(resolved.name, *expected);
        }

        // 已保存三槽布局时，标题带识别也应自动回退到四槽布局并全部命中。
        let band = layout
            .offer_band_bounds(1920, 1080, 0.06)
            .expect("offer band bounds");
        let band_image = band.crop_from(&image).expect("crop offer band");
        let fallback = recognize_offer_band(
            &engine,
            &band_image,
            band.x,
            band.y,
            1920,
            1080,
            &layout,
            &bundle,
            None,
        )
        .expect("recognize four-card offer band");
        assert_eq!(fallback.len(), 4);
        let fallback_names: Vec<String> = match_slots_to_bundle(&bundle, &fallback)
            .into_iter()
            .filter_map(|slot| slot.resolved.map(|resolved| resolved.name))
            .collect();
        assert_eq!(
            fallback_names,
            names.iter().map(|name| name.to_string()).collect::<Vec<_>>()
        );
    }
}
