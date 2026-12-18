use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use image::{imageops, RgbaImage};
use ort::environment::Environment;
use ort::session::Session;
use ort::value::TensorRef;

use crate::error::CaptureError;

pub const DEFAULT_OCR_DIR: &str = "data/models/ocr";
pub const OCR_MODEL_FILE: &str = "ch_PP-OCRv4_rec_infer.onnx";
pub const OCR_DET_MODEL_FILE: &str = "ch_PP-OCRv4_det_infer.onnx";
pub const OCR_DICT_FILE: &str = "ppocr_keys_v1.txt";
pub const OCR_MODEL_URLS: &[&str] = &[
    "https://hf-mirror.net/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
    "https://aifasthub.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
    "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
    "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_rec_infer.onnx",
];
pub const OCR_DET_MODEL_URLS: &[&str] = &[
    "https://hf-mirror.net/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
    "https://aifasthub.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
    "https://hf-mirror.com/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
    "https://huggingface.co/SWHL/RapidOCR/resolve/main/PP-OCRv4/ch_PP-OCRv4_det_infer.onnx",
];
pub const OCR_DICT_URLS: &[&str] = &[
    "https://fastly.jsdelivr.net/gh/PaddlePaddle/PaddleOCR@main/ppocr/utils/ppocr_keys_v1.txt",
    "https://raw.githubusercontent.com/PaddlePaddle/PaddleOCR/main/ppocr/utils/ppocr_keys_v1.txt",
];
pub const OCR_MIN_MODEL_BYTES: u64 = 1_000_000;
pub const OCR_MIN_DICT_LINES: usize = 1000;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

/// ONNX Runtime 2.x 每个进程只允许创建一个 Environment，REC 与 DET 引擎共用同一实例。
pub(crate) fn shared_ort_env() -> Result<&'static Environment, CaptureError> {
    ORT_ENV
        .get_or_init(|| {
            ort::init()
                .with_name("hexhelper-ocr")
                .build()
                .map_err(|error| format!("初始化 ONNX Runtime 环境失败: {error}"))
        })
        .as_ref()
        .map_err(|message| CaptureError::Ocr(message.clone()))
}

const REC_HEIGHT: u32 = 48;
const REC_MAX_WIDTH: u32 = 320;
const REC_MIN_WIDTH: u32 = 32;

pub fn default_ocr_dir() -> PathBuf {
    PathBuf::from(DEFAULT_OCR_DIR)
}

pub fn default_ocr_model_path() -> PathBuf {
    default_ocr_dir().join(OCR_MODEL_FILE)
}

pub fn default_ocr_det_model_path() -> PathBuf {
    default_ocr_dir().join(OCR_DET_MODEL_FILE)
}

pub fn default_ocr_dict_path() -> PathBuf {
    default_ocr_dir().join(OCR_DICT_FILE)
}

#[derive(Debug, Clone, PartialEq)]
pub struct OcrLine {
    pub text: String,
    pub confidence: f32,
}

/// 本地中文 OCR 抽象：接收裁剪后的单行文本区域图像。
pub trait OcrEngine: Send + Sync {
    fn recognize(&self, image: &RgbaImage) -> Result<OcrLine, CaptureError>;
}

pub struct OnnxOcrEngine {
    _environment: Environment,
    session: Mutex<Session>,
    dictionary: Vec<String>,
    input_name: String,
}

impl OnnxOcrEngine {
    pub fn from_default_paths() -> Result<Self, CaptureError> {
        Self::from_paths(&default_ocr_model_path(), &default_ocr_dict_path())
    }

    pub fn from_paths(model_path: &Path, dict_path: &Path) -> Result<Self, CaptureError> {
        if !model_path.exists() {
            return Err(CaptureError::OcrModelMissing {
                path: model_path.display().to_string(),
            });
        }
        if !dict_path.exists() {
            return Err(CaptureError::OcrModelMissing {
                path: dict_path.display().to_string(),
            });
        }
        let dictionary = load_dictionary(dict_path)?;
        let environment = shared_ort_env()?.clone();
        let mut builder = Session::builder(&environment)
            .map_err(|error| CaptureError::Ocr(format!("创建 ONNX 会话构建器失败: {error}")))?
            .with_intra_threads(1)
            .map_err(|error| CaptureError::Ocr(format!("设置 OCR 单线程推理失败: {error}")))?
            .with_inter_threads(1)
            .map_err(|error| CaptureError::Ocr(format!("设置 OCR 单线程调度失败: {error}")))?;
        let session = builder
            .commit_from_file(model_path)
            .map_err(|error| CaptureError::Ocr(format!("加载 OCR 模型失败: {error}")))?;
        let input_name = session
            .inputs()
            .first()
            .map(|input| input.name().to_string())
            .unwrap_or_else(|| "x".to_string());
        Ok(Self {
            _environment: environment,
            session: Mutex::new(session),
            dictionary,
            input_name,
        })
    }

    fn decode(&self, probs: &[f32], shape: &[i64]) -> Result<OcrLine, CaptureError> {
        let classes = shape
            .last()
            .copied()
            .filter(|dim| *dim > 0)
            .ok_or_else(|| CaptureError::Ocr(format!("OCR 输出维度非法: {shape:?}")))?
            as usize;
        if classes == 0 || probs.len() < classes {
            return Err(CaptureError::Ocr(format!(
                "OCR 输出数据长度 {} 与类别数 {classes} 不匹配",
                probs.len()
            )));
        }
        let timesteps = probs.len() / classes;
        let mut text = String::new();
        let mut score_sum = 0.0f32;
        let mut char_count = 0usize;
        let mut previous = 0usize;
        for step in 0..timesteps {
            let row = &probs[step * classes..(step + 1) * classes];
            let mut best_index = 0usize;
            let mut best_score = f32::NEG_INFINITY;
            for (index, score) in row.iter().enumerate() {
                if *score > best_score {
                    best_score = *score;
                    best_index = index;
                }
            }
            if best_index != 0 && best_index != previous {
                if let Some(symbol) = self.symbol(best_index) {
                    text.push_str(symbol);
                    score_sum += best_score;
                    char_count += 1;
                }
            }
            previous = best_index;
        }
        let confidence = if char_count == 0 {
            0.0
        } else {
            score_sum / char_count as f32
        };
        Ok(OcrLine { text, confidence })
    }

    fn symbol(&self, index: usize) -> Option<&str> {
        if index == 0 {
            return None;
        }
        if index <= self.dictionary.len() {
            return self.dictionary.get(index - 1).map(String::as_str);
        }
        if index == self.dictionary.len() + 1 {
            return Some(" ");
        }
        None
    }
}

fn load_dictionary(path: &Path) -> Result<Vec<String>, CaptureError> {
    let text = std::fs::read_to_string(path).map_err(|source| CaptureError::ImageIo {
        path: path.display().to_string(),
        source,
    })?;
    let mut dictionary: Vec<String> = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r').to_string())
        .collect();
    if dictionary.last().is_some_and(|line| line.is_empty()) {
        dictionary.pop();
    }
    if dictionary.len() < OCR_MIN_DICT_LINES {
        return Err(CaptureError::Ocr(format!(
            "OCR 字符字典行数过少 ({} < {OCR_MIN_DICT_LINES}): {}",
            dictionary.len(),
            path.display()
        )));
    }
    Ok(dictionary)
}

impl OcrEngine for OnnxOcrEngine {
    fn recognize(&self, image: &RgbaImage) -> Result<OcrLine, CaptureError> {
        if image.width() == 0 || image.height() == 0 {
            return Err(CaptureError::Ocr("OCR 输入图像为空".to_string()));
        }
        let target_width = ((image.width() as f64 * REC_HEIGHT as f64 / image.height() as f64)
            .round() as u32)
            .clamp(REC_MIN_WIDTH, REC_MAX_WIDTH);
        let resized = imageops::resize(image, target_width, REC_HEIGHT, imageops::FilterType::Triangle);
        let width = target_width as usize;
        let height = REC_HEIGHT as usize;
        let stride = width * height;
        let mut data = vec![0.0f32; 3 * stride];
        for (x, y, pixel) in resized.enumerate_pixels() {
            let offset = y as usize * width + x as usize;
            for channel in 0..3 {
                data[channel * stride + offset] = (pixel[channel] as f32 / 255.0 - 0.5) / 0.5;
            }
        }
        let tensor = TensorRef::from_array_view((
            vec![1usize, 3, height, width],
            data.as_slice(),
        ))
        .map_err(|error| CaptureError::Ocr(format!("构建 OCR 输入张量失败: {error}")))?;
        let mut session = self
            .session
            .lock()
            .map_err(|_| CaptureError::Ocr("OCR 会话锁已损坏".to_string()))?;
        let outputs = session
            .run(ort::inputs![self.input_name.as_str() => tensor])
            .map_err(|error| CaptureError::Ocr(format!("ONNX OCR 推理失败: {error}")))?;
        let (shape, probs) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|error| CaptureError::Ocr(format!("读取 OCR 输出张量失败: {error}")))?;
        let shape_vec: Vec<i64> = shape.iter().copied().collect();
        self.decode(probs, &shape_vec)
    }
}
