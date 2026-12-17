#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    #[error("窗口截屏失败: {0}")]
    Window(String),
    #[error("图像读取失败 ({path}): {source}")]
    ImageIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("图像解码/编码失败: {0}")]
    Image(String),
    #[error("OCR 模型文件缺失 ({path})，请先运行 `cargo run -p hex-cli -- download-ocr`")]
    OcrModelMissing { path: String },
    #[error("OCR 模型加载/推理失败: {0}")]
    Ocr(String),
    #[error("布局文件读写失败 ({path}): {source}")]
    LayoutIo {
        path: String,
        #[source]
        source: std::io::Error,
    },
    #[error("布局 JSON 解析失败 ({path}): {source}")]
    LayoutJson {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("布局无效: {0}")]
    InvalidLayout(String),
    #[error("裁剪区域无效: {0}")]
    InvalidCrop(String),
    #[error("字体加载失败: {0}")]
    Font(String),
}
