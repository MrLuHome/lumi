//! 阶段 4：天空素材导入命令。
//!
//! 前端 `<input type="file">` 读出 data URL 后调用本命令，后端负责解码、校验、
//! 压缩到合理尺寸并写入应用数据目录，返回本地绝对路径。这样 `EditParams`
//! 里只保存路径（可随项目序列化），不会把大段 base64 塞进参数与历史快照。

use base64::Engine as _;
use tauri::{AppHandle, Manager};

use crate::error::{AppError, AppResult};

/// 允许的最大原始数据量（32MB，覆盖 4000px 级别的天空照片）。
const MAX_IMPORT_BYTES: usize = 32 * 1024 * 1024;
/// 保存到磁盘时的最大边长（自定义天空不需要超过 2560px）。
const MAX_STORED_EDGE: u32 = 2560;

/// 导入自定义天空素材，返回本地缓存路径。
#[tauri::command]
pub fn import_sky_image(app: AppHandle, data_url: String) -> AppResult<String> {
    let payload = data_url
        .split_once(',')
        .map(|(_, payload)| payload)
        .filter(|_| data_url.starts_with("data:image/"))
        .ok_or_else(|| {
            AppError::InvalidInput("天空素材格式不正确：需要 data:image/... 的 base64 数据".into())
        })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(payload.as_bytes())
        .map_err(|error| AppError::InvalidInput(format!("天空素材 base64 解码失败：{error}")))?;
    if bytes.is_empty() {
        return Err(AppError::InvalidInput("天空素材为空".into()));
    }
    if bytes.len() > MAX_IMPORT_BYTES {
        return Err(AppError::InvalidInput(format!(
            "天空素材过大（{}MB），请选择 32MB 以内的图片",
            bytes.len() / (1024 * 1024)
        )));
    }
    let decoded = image::load_from_memory(&bytes)
        .map_err(|error| AppError::Decode(format!("天空素材解码失败：{error}")))?;
    if decoded.width() < 64 || decoded.height() < 64 {
        return Err(AppError::InvalidInput("天空素材尺寸过小（至少 64×64）".into()));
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
        .join("sky-assets");
    std::fs::create_dir_all(&directory)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let path = directory.join(format!("sky_{stamp}.png"));
    stored
        .to_rgb8()
        .save_with_format(&path, image::ImageFormat::Png)
        .map_err(|error| AppError::Encode(format!("天空素材保存失败：{error}")))?;
    Ok(path.to_string_lossy().into_owned())
}
