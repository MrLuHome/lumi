//! Segmentation Engine：统一分割任务调度（阶段 1 基础设施骨架）。
//!
//! 目标：一个能力一个入口，能力表如实反映「有什么、缺什么」。
//!
//! | 任务 | 现状 | Provider |
//! |---|---|---|
//! | 人脸检测 | 可用 | YuNet（CPU，随包权重） |
//! | 皮肤语义解析 | 可用（需人脸几何） | MediaPipe Selfie Multiclass |
//! | 全图人物分割 | **缺失** | 无（当前只有单脸 ROI 语义分割） |
//! | 天空分割 | **缺失** | 无 |
//! | 牙齿/口腔分割 | **缺失** | 无 |
//! | 通用物体分割 | **缺失** | 无 |
//!
//! 缺失任务必须返回 `SegDegrade::ModelUnavailable` 与空蒙版，
//! **禁止**用 HSV 阈值、嘴部椭圆、几何形状冒充语义分割结果 —— 这是阶段 3/4 的
//! 硬约束。调用方拿到 `degraded` 后必须在 UI 上显示真实原因。

use std::path::Path;
use std::time::Instant;

use serde::Serialize;

use crate::ai::face::FaceEngine;
use crate::ai_engine::face_frame::{is_trustworthy_detection, FaceFrame};
use crate::ai_engine::mask::{MaskBuffer, MaskQuality};
use crate::ai_engine::skin_segmentation;
use crate::error::{AppError, AppResult};
use crate::image_engine::buffer::Image16;
use crate::image_engine::cancel::CancelToken;
use crate::image_engine::params::ManualMask;

/// 分割任务类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SegTask {
    FaceDetect,
    SkinParsing,
    Person,
    Sky,
    Teeth,
    Object,
}

impl SegTask {
    pub fn id(&self) -> &'static str {
        match self {
            Self::FaceDetect => "faceDetect",
            Self::SkinParsing => "skinParsing",
            Self::Person => "person",
            Self::Sky => "sky",
            Self::Teeth => "teeth",
            Self::Object => "object",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Self::FaceDetect => "人脸检测",
            Self::SkinParsing => "皮肤解析",
            Self::Person => "人物分割",
            Self::Sky => "天空分割",
            Self::Teeth => "牙齿分割",
            Self::Object => "物体分割",
        }
    }
}

/// 分割结果的来源（用于 UI 与报告，不允许虚报）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SegProvider {
    YuNet,
    MediaPipeSelfie,
}

impl SegProvider {
    pub fn label(&self) -> &'static str {
        match self {
            Self::YuNet => "YuNet（本地 CPU）",
            Self::MediaPipeSelfie => "MediaPipe Selfie（本地 CPU）",
        }
    }
}

/// 降级原因（必须显示给用户）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SegDegrade {
    /// 该任务没有可用的本地模型或权重未通过许可/契约闸门。
    ModelUnavailable { task: SegTask, hint: &'static str },
    /// 任务需要人脸几何，但调用方没有提供。
    NeedsFaceGeometry,
}

impl SegDegrade {
    pub fn message(&self) -> &'static str {
        match self {
            Self::ModelUnavailable { hint, .. } => hint,
            Self::NeedsFaceGeometry => "该分割需要先完成人脸检测（提供人脸几何）",
        }
    }
}

/// 单个任务的能力声明。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegCapability {
    pub task: SegTask,
    pub available: bool,
    pub providers: Vec<SegProvider>,
    /// 不可用时的真实原因（为空表示可用）。
    pub reason: Option<&'static str>,
}

/// 能力表：UI 与阶段报告都从这里读，禁止各功能自己猜。
pub fn capabilities() -> Vec<SegCapability> {
    vec![
        SegCapability {
            task: SegTask::FaceDetect,
            available: true,
            providers: vec![SegProvider::YuNet],
            reason: None,
        },
        SegCapability {
            task: SegTask::SkinParsing,
            available: true,
            providers: vec![SegProvider::MediaPipeSelfie],
            reason: None,
        },
        SegCapability {
            task: SegTask::Person,
            available: false,
            providers: vec![],
            reason: Some("缺少全图人物/背景分割模型（现有语义分割只在单脸 ROI 内运行）"),
        },
        SegCapability {
            task: SegTask::Sky,
            available: false,
            providers: vec![],
            reason: Some("缺少天空分割模型；不允许用 HSV 阈值冒充 AI 天空识别"),
        },
        SegCapability {
            task: SegTask::Teeth,
            available: false,
            providers: vec![],
            reason: Some("缺少牙齿/口腔语义模型；不允许用嘴部椭圆冒充牙齿分割"),
        },
        SegCapability {
            task: SegTask::Object,
            available: false,
            providers: vec![],
            reason: Some("缺少通用物体分割模型（需通过模型许可与 tract 契约闸门）"),
        },
    ]
}

/// 分割调用上下文：调用方把已有的人脸/模型句柄传进来，引擎不自己持有资源。
pub struct SegContext<'a> {
    pub image: &'a Image16,
    /// 已检测到的人脸（FaceDetect 任务可忽略）。
    pub faces: Option<&'a [FaceFrame]>,
    /// 手动蒙版（皮肤解析时叠加画笔/橡皮擦）。
    pub manual: Option<&'a ManualMask>,
    /// 人脸检测引擎（FaceDetect 必填）。
    pub face_engine: Option<&'a FaceEngine>,
    /// 人脸检测模型路径（FaceDetect 必填）。
    pub face_model_path: Option<&'a Path>,
    pub cancel: &'a CancelToken,
}

/// 分割框（比蒙版更适合人脸检测任务，坐标是图像像素）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SegBox {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    pub score: f32,
}

/// 统一分割输出。
#[derive(Debug, Clone)]
pub struct SegOutput {
    pub task: SegTask,
    pub mask: MaskBuffer,
    pub boxes: Vec<SegBox>,
    pub confidence: f32,
    pub provider: Option<SegProvider>,
    pub degraded: Option<SegDegrade>,
    pub quality: MaskQuality,
    pub elapsed_ms: u64,
}

impl SegOutput {
    fn degraded_with(task: SegTask, degrade: SegDegrade, elapsed_ms: u64) -> Self {
        let mask = MaskBuffer::new(0, 0, 1, 1);
        Self {
            task,
            quality: mask.quality(),
            mask,
            boxes: Vec::new(),
            confidence: 0.0,
            provider: None,
            degraded: Some(degrade),
            elapsed_ms,
        }
    }
}

/// 执行分割任务。
pub fn run(task: SegTask, ctx: &SegContext) -> AppResult<SegOutput> {
    let start = Instant::now();
    ctx.cancel.check()?;
    let output = match task {
        SegTask::FaceDetect => run_face_detect(ctx, start)?,
        SegTask::SkinParsing => run_skin_parsing(ctx, start)?,
        SegTask::Person | SegTask::Sky | SegTask::Teeth | SegTask::Object => {
            let capability = capabilities()
                .into_iter()
                .find(|capability| capability.task == task)
                .expect("capability table must cover all tasks");
            let hint = capability.reason.unwrap_or("缺少该任务的本地模型");
            SegOutput::degraded_with(
                task,
                SegDegrade::ModelUnavailable { task, hint },
                start.elapsed().as_millis() as u64,
            )
        }
    };
    Ok(output)
}

fn run_face_detect(ctx: &SegContext, start: Instant) -> AppResult<SegOutput> {
    let (Some(engine), Some(model_path)) = (ctx.face_engine, ctx.face_model_path) else {
        return Ok(SegOutput::degraded_with(
            SegTask::FaceDetect,
            SegDegrade::ModelUnavailable {
                task: SegTask::FaceDetect,
                hint: "人脸检测模型不可用：需要模型路径与检测引擎",
            },
            start.elapsed().as_millis() as u64,
        ));
    };
    if !model_path.is_file() {
        return Ok(SegOutput::degraded_with(
            SegTask::FaceDetect,
            SegDegrade::ModelUnavailable {
                task: SegTask::FaceDetect,
                hint: "安装包中缺少人脸检测模型",
            },
            start.elapsed().as_millis() as u64,
        ));
    }
    let (width, height) = ctx.image.dimensions();
    let result = engine.detect(model_path, ctx.image, width, height, &mut |_, _| {})?;
    ctx.cancel.check()?;
    let frames: Vec<FaceFrame> = result
        .faces
        .iter()
        .map(|face| FaceFrame::from_detected(face, width, height))
        .filter(|frame| is_trustworthy_detection(frame))
        .collect();
    let boxes: Vec<SegBox> = frames
        .iter()
        .map(|face| SegBox {
            x0: (face.x * width as f32).round() as i32,
            y0: (face.y * height as f32).round() as i32,
            x1: ((face.x + face.width) * width as f32).round() as i32,
            y1: ((face.y + face.height) * height as f32).round() as i32,
            score: face.score,
        })
        .collect();
    // 人脸区域蒙版：把检测框并成一张 ROI 蒙版。这是真实检测结果，不是语义分割。
    let mask = boxes_to_mask(&boxes, width, height);
    let confidence = if boxes.is_empty() {
        0.0
    } else {
        boxes.iter().map(|b| b.score).sum::<f32>() / boxes.len() as f32
    };
    let quality = mask.quality();
    Ok(SegOutput {
        task: SegTask::FaceDetect,
        mask,
        boxes,
        confidence,
        provider: Some(SegProvider::YuNet),
        degraded: None,
        quality,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

fn run_skin_parsing(ctx: &SegContext, start: Instant) -> AppResult<SegOutput> {
    let face = ctx
        .faces
        .and_then(|faces| faces.first())
        .ok_or_else(|| AppError::InvalidInput("皮肤解析需要人脸几何".into()))?;
    let manual = ctx.manual.cloned().unwrap_or_default();
    // 先如实检测模型是否可用：模型缺失时 build_skin_mask 会静默退回几何蒙版，
    // 引擎层必须把这件事暴露成 degraded，而不是假装是语义解析。
    let model_available = skin_segmentation::model_available();
    let skin = skin_segmentation::build_skin_mask(ctx.image, face, &manual)?;
    ctx.cancel.check()?;
    let mask = MaskBuffer::from(&skin);
    let quality = mask.quality();
    let degraded = if model_available {
        None
    } else {
        Some(SegDegrade::ModelUnavailable {
            task: SegTask::SkinParsing,
            hint: "皮肤分割模型未安装：当前蒙版由几何近似生成，不是语义解析",
        })
    };
    Ok(SegOutput {
        task: SegTask::SkinParsing,
        mask,
        boxes: Vec::new(),
        confidence: quality.coverage,
        provider: if model_available {
            Some(SegProvider::MediaPipeSelfie)
        } else {
            None
        },
        degraded,
        quality,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

fn boxes_to_mask(boxes: &[SegBox], width: u32, height: u32) -> MaskBuffer {
    if boxes.is_empty() {
        return MaskBuffer::new(0, 0, 1, 1);
    }
    let x0 = boxes.iter().map(|b| b.x0).min().unwrap_or(0).max(0);
    let y0 = boxes.iter().map(|b| b.y0).min().unwrap_or(0).max(0);
    let x1 = boxes
        .iter()
        .map(|b| b.x1)
        .max()
        .unwrap_or(0)
        .min(width as i32);
    let y1 = boxes
        .iter()
        .map(|b| b.y1)
        .max()
        .unwrap_or(0)
        .min(height as i32);
    if x1 <= x0 || y1 <= y0 {
        return MaskBuffer::new(0, 0, 1, 1);
    }
    let mut mask = MaskBuffer::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32);
    for b in boxes {
        for y in b.y0.max(y0)..b.y1.min(y1) {
            for x in b.x0.max(x0)..b.x1.min(x1) {
                mask.set_local((x - x0) as u32, (y - y0) as u32, 1.0);
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_table_covers_every_task() {
        let caps = capabilities();
        for task in [
            SegTask::FaceDetect,
            SegTask::SkinParsing,
            SegTask::Person,
            SegTask::Sky,
            SegTask::Teeth,
            SegTask::Object,
        ] {
            assert!(
                caps.iter().any(|c| c.task == task),
                "能力表缺少 {:?}",
                task
            );
        }
    }

    #[test]
    fn missing_tasks_have_honest_reasons() {
        for task in [SegTask::Person, SegTask::Sky, SegTask::Teeth, SegTask::Object] {
            let cap = capabilities().into_iter().find(|c| c.task == task).unwrap();
            assert!(!cap.available);
            assert!(cap.reason.is_some());
        }
    }
}
