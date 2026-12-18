use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::ocr::{
    OCR_DET_MODEL_FILE, OCR_DET_MODEL_URLS, OCR_DICT_FILE, OCR_DICT_URLS, OCR_MIN_DICT_LINES,
    OCR_MIN_MODEL_BYTES, OCR_MODEL_FILE, OCR_MODEL_URLS,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrAssetsStatus {
    pub model_path: PathBuf,
    pub det_model_path: PathBuf,
    pub dict_path: PathBuf,
    pub model_bytes: u64,
    pub det_model_bytes: u64,
    pub dict_lines: usize,
    pub model_ready: bool,
    pub det_ready: bool,
    pub dict_ready: bool,
    pub ready: bool,
    pub issues: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrAssetsReport {
    pub status: OcrAssetsStatus,
    pub downloaded: Vec<String>,
    pub skipped: Vec<String>,
    pub messages: Vec<String>,
}

/// 检查 OCR 模型与字典是否就绪（仅本地文件校验，不访问网络）。
pub fn ocr_assets_status(dir: &Path) -> OcrAssetsStatus {
    let model_path = dir.join(OCR_MODEL_FILE);
    let det_model_path = dir.join(OCR_DET_MODEL_FILE);
    let dict_path = dir.join(OCR_DICT_FILE);
    let mut issues = Vec::new();

    let model_bytes = std::fs::metadata(&model_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let model_ready = if model_bytes == 0 {
        issues.push(format!("缺少 OCR 模型: {}", model_path.display()));
        false
    } else if model_bytes < OCR_MIN_MODEL_BYTES {
        issues.push(format!(
            "OCR 模型文件过小 ({} < {OCR_MIN_MODEL_BYTES} bytes)",
            model_bytes
        ));
        false
    } else if file_prefix_contains_html(&model_path) {
        issues.push("OCR 模型文件疑似 HTML 错误页".to_string());
        false
    } else {
        true
    };

    let det_model_bytes = std::fs::metadata(&det_model_path)
        .map(|meta| meta.len())
        .unwrap_or(0);
    let det_ready = det_model_bytes >= OCR_MIN_MODEL_BYTES && !file_prefix_contains_html(&det_model_path);

    let mut dict_lines = 0usize;
    let dict_ready = match std::fs::read(&dict_path) {
        Ok(bytes) => match validate_dict_bytes(&bytes) {
            Ok(lines) => {
                dict_lines = lines;
                true
            }
            Err(message) => {
                issues.push(message);
                false
            }
        },
        Err(_) => {
            issues.push(format!("缺少 OCR 字典: {}", dict_path.display()));
            false
        }
    };

    OcrAssetsStatus {
        model_path,
        det_model_path,
        dict_path,
        model_bytes,
        det_model_bytes,
        dict_lines,
        model_ready,
        det_ready,
        dict_ready,
        ready: model_ready && dict_ready,
        issues,
    }
}

fn file_prefix_contains_html(path: &Path) -> bool {
    let Ok(bytes) = std::fs::read(path) else {
        return false;
    };
    bytes
        .windows(5)
        .take(4096)
        .any(|window| window.eq_ignore_ascii_case(b"<html"))
}

fn validate_model_bytes(bytes: &[u8]) -> Result<(), String> {
    if (bytes.len() as u64) < OCR_MIN_MODEL_BYTES {
        return Err(format!(
            "文件过小 ({} < {OCR_MIN_MODEL_BYTES} bytes)",
            bytes.len()
        ));
    }
    if bytes
        .windows(5)
        .any(|window| window.eq_ignore_ascii_case(b"<html"))
    {
        return Err("返回内容疑似 HTML 错误页".to_string());
    }
    Ok(())
}

fn validate_dict_bytes(bytes: &[u8]) -> Result<usize, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| format!("字典不是合法 UTF-8: {error}"))?;
    let lines = text.lines().count();
    if lines < OCR_MIN_DICT_LINES {
        return Err(format!("字典行数过少 ({lines} < {OCR_MIN_DICT_LINES})"));
    }
    Ok(lines)
}

/// 幂等下载 OCR 模型与字典：已存在且校验通过时跳过，失败时保留旧文件。
pub async fn ensure_ocr_assets(dir: &Path) -> Result<OcrAssetsReport, String> {
    std::fs::create_dir_all(dir)
        .map_err(|error| format!("创建 OCR 目录 {} 失败: {error}", dir.display()))?;
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(120))
        .connect_timeout(Duration::from_secs(10))
        .no_proxy()
        .user_agent("HexHelper/0.1")
        .build()
        .map_err(|error| format!("构建下载客户端失败: {error}"))?;

    let mut downloaded = Vec::new();
    let mut skipped = Vec::new();
    let mut messages = Vec::new();

    ensure_asset(
        &client,
        &dir.join(OCR_MODEL_FILE),
        OCR_MODEL_URLS,
        "PP-OCRv4 中文识别模型",
        validate_model_bytes,
        &mut downloaded,
        &mut skipped,
        &mut messages,
    )
    .await?;
    ensure_asset(
        &client,
        &dir.join(OCR_DET_MODEL_FILE),
        OCR_DET_MODEL_URLS,
        "PP-OCRv4 文本检测模型",
        validate_model_bytes,
        &mut downloaded,
        &mut skipped,
        &mut messages,
    )
    .await?;
    ensure_asset(
        &client,
        &dir.join(OCR_DICT_FILE),
        OCR_DICT_URLS,
        "PP-OCRv4 中文字符字典",
        |bytes| validate_dict_bytes(bytes).map(|_| ()),
        &mut downloaded,
        &mut skipped,
        &mut messages,
    )
    .await?;

    let status = ocr_assets_status(dir);
    Ok(OcrAssetsReport {
        status,
        downloaded,
        skipped,
        messages,
    })
}

#[allow(clippy::too_many_arguments)]
async fn ensure_asset(
    client: &reqwest::Client,
    path: &Path,
    urls: &[&str],
    label: &str,
    validate: impl Fn(&[u8]) -> Result<(), String>,
    downloaded: &mut Vec<String>,
    skipped: &mut Vec<String>,
    messages: &mut Vec<String>,
) -> Result<(), String> {
    if path.exists() {
        let existing = std::fs::read(path)
            .map_err(|error| format!("读取已有文件 {} 失败: {error}", path.display()))?;
        if validate(&existing).is_ok() {
            skipped.push(label.to_string());
            messages.push(format!(
                "{label} 已存在且校验通过，跳过下载: {}",
                path.display()
            ));
            return Ok(());
        }
        messages.push(format!(
            "{label} 已存在但校验失败，重新下载: {}",
            path.display()
        ));
    }

    let mut errors = Vec::new();
    for round in 0..3 {
        for url in urls {
            let response = match client.get(*url).send().await {
                Ok(response) => response,
                Err(error) => {
                    let mut detail = format!("{error}");
                    let mut source = std::error::Error::source(&error);
                    while let Some(cause) = source {
                        detail.push_str(&format!(": {cause}"));
                        source = cause.source();
                    }
                    errors.push(format!("{url} -> 请求失败: {detail}"));
                    continue;
                }
            };
            let status = response.status();
            if !status.is_success() {
                errors.push(format!("{url} -> HTTP {status}"));
                continue;
            }
            let bytes = match response.bytes().await {
                Ok(bytes) => bytes,
                Err(error) => {
                    errors.push(format!("{url} -> 读取响应失败: {error}"));
                    continue;
                }
            };
            if let Err(error) = validate(&bytes) {
                errors.push(format!("{url} -> 校验失败: {error}"));
                continue;
            }
            write_atomic(path, &bytes)?;
            downloaded.push(label.to_string());
            messages.push(format!(
                "已下载 {label}: {} ({} bytes)",
                path.display(),
                bytes.len()
            ));
            return Ok(());
        }
        if round < 2 {
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    }
    Err(format!(
        "下载 {label} 失败，已尝试全部镜像:\n  {}",
        errors.join("\n  ")
    ))
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes)
        .map_err(|error| format!("写入临时文件 {} 失败: {error}", tmp.display()))?;
    if path.exists() {
        std::fs::remove_file(path)
            .map_err(|error| format!("替换旧文件 {} 失败: {error}", path.display()))?;
    }
    std::fs::rename(&tmp, path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("重命名 {} 失败: {error}", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hexhelper-ocr-download-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn reports_missing_and_ready_assets() {
        let dir = temp_dir("status");
        let missing = ocr_assets_status(&dir);
        assert!(!missing.ready);
        assert!(missing.issues.iter().any(|issue| issue.contains("缺少 OCR 模型")));
        assert!(missing.issues.iter().any(|issue| issue.contains("缺少 OCR 字典")));

        std::fs::write(
            dir.join(OCR_MODEL_FILE),
            vec![0u8; OCR_MIN_MODEL_BYTES as usize],
        )
        .unwrap();
        let dict: String = (0..OCR_MIN_DICT_LINES)
            .map(|index| format!("字{index}\n"))
            .collect();
        std::fs::write(dir.join(OCR_DICT_FILE), dict).unwrap();
        let ready = ocr_assets_status(&dir);
        assert!(ready.model_ready);
        assert!(ready.dict_ready);
        assert!(ready.ready);
        assert!(ready.issues.is_empty());
        assert_eq!(ready.dict_lines, OCR_MIN_DICT_LINES);

        std::fs::write(dir.join(OCR_MODEL_FILE), b"<html>not a model</html>").unwrap();
        let html_like = ocr_assets_status(&dir);
        assert!(!html_like.model_ready);
        assert!(!html_like.ready);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
