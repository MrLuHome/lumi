//! Render Pipeline 目标策略：预览与导出共用同一渲染函数，本模块只负责
//! 「以什么分辨率进入管线」以及「返回哪个目标的结果」。
//!
//! 之前预览/导出各自在命令层做 resize + 调 `pipeline::render_*`，策略分散，
//! 容易出现「预览加了某个前置处理、导出忘了」的不一致。这里把目标归一化：
//!
//! - `RenderTarget::Preview { max_edge, interactive }`：长边缩放到 `max_edge`
//!   （已经更小则原样），interactive 表示拖滑杆时的低延迟档，后续阶段用它决定
//!   是否跳过高成本子步骤；
//! - `RenderTarget::Export`：全分辨率。
//!
//! 两个目标调用**同一个** `pipeline::render_with_report`，因此当输入分辨率相同
//! 时像素结果必须逐字节一致（有测试锁定）。

use std::time::Instant;

use serde::Serialize;

use crate::ai_engine::face_frame::FaceFrame;
use crate::error::AppResult;
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::EditParams;
use crate::image_engine::pipeline::{self, PipelineReport, ProgressFn};

/// 渲染目标。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RenderTarget {
    /// 预览：长边不超过 `max_edge`。
    #[serde(rename_all = "camelCase")]
    Preview {
        max_edge: u32,
        /// 交互中（拖滑杆）为 true，成本更高的阶段可据此降级。
        interactive: bool,
    },
    /// 导出：全分辨率。
    Export,
}

impl RenderTarget {
    pub fn preview(max_edge: u32) -> Self {
        Self::Preview {
            max_edge: max_edge.max(1),
            interactive: false,
        }
    }

    pub fn interactive_preview(max_edge: u32) -> Self {
        Self::Preview {
            max_edge: max_edge.max(1),
            interactive: true,
        }
    }

    pub fn is_preview(&self) -> bool {
        matches!(self, Self::Preview { .. })
    }

    pub fn is_interactive(&self) -> bool {
        matches!(
            self,
            Self::Preview {
                interactive: true,
                ..
            }
        )
    }

    /// 工作分辨率（预览会等比缩小，导出保持原尺寸）。
    pub fn working_size(&self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Preview { max_edge, .. } => {
                let longest = width.max(height);
                if longest <= *max_edge || width == 0 || height == 0 {
                    return (width, height);
                }
                let scale = *max_edge as f32 / longest as f32;
                (
                    ((width as f32 * scale).round() as u32).max(1),
                    ((height as f32 * scale).round() as u32).max(1),
                )
            }
            Self::Export => (width, height),
        }
    }
}

/// 渲染结果：像素 + 报告 + 目标的实际工作尺寸。
#[derive(Debug)]
pub struct RenderOutcome {
    pub image: Image16,
    pub report: PipelineReport,
    /// 预览缩小的比例（导出恒为 1.0）。
    pub scale: f64,
    pub target: RenderTarget,
    pub elapsed_ms: u64,
}

/// 按目标渲染。预览与导出共用 `pipeline::render_with_report`。
pub fn render_for_target(
    image: &Image16,
    params: &EditParams,
    faces: &[FaceFrame],
    target: RenderTarget,
    cancel: &CancelToken,
    progress: ProgressFn<'_>,
) -> AppResult<RenderOutcome> {
    let start = Instant::now();
    let (width, height) = image.dimensions();
    let (work_width, work_height) = target.working_size(width, height);
    let base = if (work_width, work_height) == (width, height) {
        image.clone()
    } else {
        image_engine_resize(image, work_width, work_height)
    };
    let scale = work_width as f64 / width.max(1) as f64;
    let (rendered, report) = pipeline::render_with_report(&base, params, faces, cancel, progress)?;
    Ok(RenderOutcome {
        image: rendered,
        report,
        scale,
        target,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

fn image_engine_resize(image: &Image16, width: u32, height: u32) -> Image16 {
    // 与 `buffer::fit_within` 共用同一个插值实现，避免两套缩放。
    crate::image_engine::buffer::resize(image, width, height)
}

/// 预览策略常量（与前端 `PREVIEW_MAX_EDGE` 保持一致的口径）。
pub const DEFAULT_PREVIEW_EDGE: u32 = 1800;

/// 便捷入口：默认预览目标。
pub fn preview(image: &Image16, params: &EditParams, faces: &[FaceFrame]) -> AppResult<Image16> {
    let cancel = CancelToken::default();
    render_for_target(
        image,
        params,
        faces,
        RenderTarget::preview(DEFAULT_PREVIEW_EDGE),
        &cancel,
        &mut |_, _| {},
    )
    .map(|outcome| outcome.image)
}


#[cfg(test)]
mod tests {
    use super::*;

    use crate::image_engine::buffer::fit_within;

    fn flat_image(width: u32, height: u32) -> Image16 {
        let mut image = Image16::new(width, height);
        for pixel in image.pixels_mut() {
            *pixel = image::Rgba([30000, 40000, 50000, u16::MAX]);
        }
        image
    }

    #[test]
    fn working_size_matches_fit_within() {
        let image = flat_image(4000, 3000);
        let target = RenderTarget::preview(1600);
        let (width, height) = target.working_size(4000, 3000);
        let fitted = fit_within(&image, 1600);
        assert_eq!((width, height), fitted.dimensions());
        assert_eq!(RenderTarget::Export.working_size(4000, 3000), (4000, 3000));
    }
}
