pub mod det;
pub mod dpi;
pub mod error;
pub mod frame;
pub mod gate;
pub mod geo;
pub mod layout;
pub mod ocr;
pub mod ocr_download;
pub mod pipeline;
pub mod shop;
pub mod synthetic;
pub mod window;
pub mod window_capture;

pub use det::{extract_boxes_from_prob_map, OnnxOcrDetEngine};
pub use dpi::enable_per_monitor_v2;
pub use error::CaptureError;
pub use frame::{load_image, save_png, FrameCapturer};
pub use gate::{
    band_fingerprint, fingerprint_diff, offer_gate, slot_gate, BandGate, FINGERPRINT_REUSE_DIFF,
};
pub use geo::{NormRect, PixelRect};
pub use layout::{layout_file_name, layout_path, LayoutConfig, DEFAULT_LAYOUT_DIR};
pub use ocr::{
    default_ocr_det_model_path, default_ocr_dict_path, default_ocr_dir, default_ocr_model_path,
    OcrEngine, OcrLine, OnnxOcrEngine, DEFAULT_OCR_DIR, OCR_DET_MODEL_FILE, OCR_DET_MODEL_URLS,
    OCR_DICT_FILE, OCR_DICT_URLS, OCR_MIN_DICT_LINES, OCR_MIN_MODEL_BYTES, OCR_MODEL_FILE,
    OCR_MODEL_URLS,
};
pub use ocr_download::{ensure_ocr_assets, ocr_assets_status, OcrAssetsReport, OcrAssetsStatus};
pub use pipeline::{
    match_slots_to_bundle, recognize_auto, recognize_layout, recognize_layout_band,
    recognize_offer_band, recognized_from_auto, AutoRecognizeResult, MatchedSlot, RecognizedSlot,
};
pub use shop::{detect_shop_open, probe_shop_open, shop_search_rect, ShopGate};
pub use synthetic::{render_augment_screenshot, SAMPLE_AUGMENT_NAMES};
pub use window::{
    client_area_from_hwnd, cursor_screen_pos, find_lol_window, is_lol_foreground, ClientArea,
};
pub use window_capture::{
    capture_screen_rect, center_frame_signature, crop_client_area, is_blank_frame,
    signature_diff, CapturedFrame, XcapFrameCapturer,
};
