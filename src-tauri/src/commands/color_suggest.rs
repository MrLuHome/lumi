//! 阶段 5：智能调色建议命令（确定性统计，不是 AI 模型）。

use std::path::Path;

use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::fit_within;
use crate::image_engine::color_suggest::{self, ColorSuggestion};
use crate::image_engine::decoder;

/// 分析原图并返回调色建议。前端把它填进统一参数，由同一条管线执行。
#[tauri::command]
pub fn suggest_color_adjustments(path: String) -> AppResult<ColorSuggestion> {
    let image = decoder::decode(Path::new(&path))
        .map_err(|error| AppError::InvalidInput(format!("无法读取图像：{error}")))?;
    let preview = fit_within(&image.image, 1600);
    Ok(color_suggest::suggest(&preview))
}
