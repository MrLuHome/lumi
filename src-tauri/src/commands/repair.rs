//! AI 修复（阶段 2）命令层：功能能力表。
//!
//! 修复本身的执行走统一渲染管线（`EditParams.repair_layers` → `pipeline`），
//! 预览与导出自动一致；这里只暴露「哪些能力真实可用、哪些降级」的信息，
//! 供 UI 如实展示，不允许前端自行编造能力。

use crate::ai_engine::repair::{capabilities, RepairFeatureCapability};
use crate::error::AppResult;

/// 四项修复能力的真实状态（自动检测是否可用、修复方法、降级原因）。
#[tauri::command]
pub fn repair_capabilities() -> AppResult<Vec<RepairFeatureCapability>> {
    Ok(capabilities())
}
