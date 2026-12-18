use hexhelper_core::{resolve_augment, KnowledgeBundle, ResolvedAugment};
use image::RgbaImage;

use crate::error::CaptureError;
use crate::geo::PixelRect;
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
        }
    }
}
