pub mod dpi;
pub mod error;
pub mod frame;
pub mod geo;
pub mod layout;
pub mod ocr;
pub mod ocr_download;
pub mod pipeline;
pub mod synthetic;
pub mod window;
pub mod window_capture;

pub use dpi::enable_per_monitor_v2;
pub use error::CaptureError;
pub use frame::{load_image, save_png, FrameCapturer};
pub use geo::{NormRect, PixelRect};
pub use layout::{layout_file_name, layout_path, LayoutConfig, DEFAULT_LAYOUT_DIR};
pub use ocr::{
    default_ocr_dict_path, default_ocr_dir, default_ocr_model_path, OcrEngine, OcrLine,
    OnnxOcrEngine, DEFAULT_OCR_DIR, OCR_DICT_FILE, OCR_DICT_URLS, OCR_MIN_DICT_LINES,
    OCR_MIN_MODEL_BYTES, OCR_MODEL_FILE, OCR_MODEL_URLS,
};
pub use ocr_download::{ensure_ocr_assets, ocr_assets_status, OcrAssetsReport, OcrAssetsStatus};
pub use pipeline::{match_slots_to_bundle, recognize_layout, MatchedSlot, RecognizedSlot};
pub use synthetic::{render_augment_screenshot, SAMPLE_AUGMENT_NAMES};
pub use window::{client_area_from_hwnd, find_lol_window, ClientArea};
pub use window_capture::{crop_client_area, XcapFrameCapturer};
