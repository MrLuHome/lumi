//! 阶段 5：AI 追色参考图导入命令。
//!
//! 与天空素材导入一致：前端 `<input type="file">` 读 data URL，后端解码、校验、
//! 缩到合理尺寸后写入应用数据目录，`EditParams` 里只保存路径。

use base64::Engine as _;
use tauri::{AppHandle, Manager};

use crate::error::{AppError, AppResult};

/// 允许的最大原始数据量（48MB，覆盖 24MP 参考图）。
const MAX_IMPORT_BYTES: usize = 48 * 1024 * 1024;
/// 保存到磁盘时的最大边长。
const MAX_STORED_EDGE: u32 = 2560;

/// 导入 AI 追色参考图，返回本地缓存路径。
#[tauri::command]
pub fn import_color_reference(app: AppHandle, data_url: String) -> AppResult<String> {
    let payload = data_url
        .split_once(',')
        .map(|(_, payload)| payload)
        .filter(|_| data_url.starts_with("data:image/"))
        .ok_or_else(|| {
            AppError::InvalidInput("参考图格式不正确：需要 data:image/... 的 base64 数据".into())
        })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.as_bytes())
        .map_err(|error| AppError::InvalidInput(format!("参考图 base64 解码失败：{error}")))?;
    if bytes.is_empty() {
        return Err(AppError::InvalidInput("参考图为空".into()));
    }
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(AppError::InvalidInput(format!(
            "参考图过大（{}MB），请选择 48MB 以内的图片",
            bytes.len() / (1024 * 1024)
        )));
    }
    let decoded = image::load_from_memory(&bytes)
        .map_err(|error| AppError::Decode(format!("参考图解码失败：{error}")))?;
    if decoded.width() < 32 || decoded.height() < 32 {
        return Err(AppError::InvalidInput(
            "参考图尺寸过小（至少 32×32）".into(),
        ));
    }
    let stored = if decoded.width().max(decoded.height()) > MAX_STORED_EDGE {
        decoded.resize(
            MAX_STORED_EDGE,
            MAX_STORED_EDGE,
            image::imageops::FilterType::Lanczos3,
        )
    } else {
        decoded
    };
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| AppError::Io(std::io::Error::other(error.to_string())))?
        .join("color-refs");
    std::fs::create_dir_all(&directory)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let path = directory.join(format!("colorref_{stamp}.png"));
    stored
        .to_rgb8()
        .save_with_format(&path, image::ImageFormat::Png)
        .map_err(|error| AppError::Encode(format!("参考图保存失败：{error}")))?;
    Ok(path.to_string_lossy().into_owned())
}
