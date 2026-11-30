//! 阶段 A · 人像感知层。
//!
//! 统一出口，向下屏蔽具体 provider；向上只暴露 `Parsing`（人类解析）与 `Mask`。
//!
//! ## 当前已接入
//!
//! | Provider | 模型 | 状态 |
//! |---|---|---|
//! | 人类解析（皮肤/头发/衣服/背景） | MediaPipe Selfie Multiclass 256×256 | ✅ 真实推理 |
//! | 人脸检测（5 点） | YuNet 2023mar | ✅（`ai::face`，不在本模块） |
//! | 人脸密集关键点（478 点） | — | ❌ 待接入（见 Phase A 报告） |
//! | 人脸语义解析（五官分区） | — | ❌ 待接入 |
//! | 人体姿态 | — | ❌ 待接入 |
//! | 自动人像/人体分割 | — | ❌ 待接入（人物蒙版仍为手绘） |

pub mod cache;
pub mod human_parsing;
pub mod mask;

pub use cache::{fingerprint, global as global_cache, PerceptionCache, PerceptionKey};
pub use human_parsing::{parse, CoverageReport, Parsing};
pub use mask::Mask;

use crate::ai_engine::face_frame::FaceGeometry;
use crate::error::AppResult;
use crate::image_engine::buffer::Image16;
use std::sync::Arc;

/// 取（或计算并缓存）一张脸的解析结果。
///
/// 这是管线唯一应该调用的入口：命中缓存时不跑任何 ONNX 推理。
pub fn parse_cached(image: &Image16, geometry: &FaceGeometry) -> AppResult<Arc<Parsing>> {
    let key = fingerprint(image, geometry);
    let cache = cache::global();
    if let Some(hit) = cache.get(key) {
        return Ok(hit);
    }
    let parsing = Arc::new(parse(image, geometry)?);
    cache.put(key, parsing.clone());
    Ok(parsing)
}
