//! 阶段 A · 人像感知层。
//!
//! 统一出口，向下屏蔽具体 provider；向上只暴露 `Parsing`（人类解析）与 `Mask`。
//!
//! ## 当前已接入
//!
//! | Provider | 模型 | 状态 |
//! |---|---|---|
//! | 人类解析（皮肤/头发/衣服/背景，单脸 ROI） | MediaPipe Selfie Multiclass 256×256 | ✅ 真实推理 |
//! | 整图人像解析（人体/背景/头发/衣服近似） | 同一模型整图输入 | ✅ 真实推理（粗粒度，非整图语义分割） |
//! | 人脸检测（5 点） | YuNet 2023mar | ✅（`ai::face`，不在本模块） |
//! | 人脸密集关键点（478 点） | — | ❌ 待接入（见 Phase A 报告） |
//! | 人脸语义解析（五官分区） | — | ❌ 待接入 |
//! | 人体姿态 | — | ❌ 待接入 |
//! | 精确人体/前景分割 | BiRefNet 类 | ❌ 未接入（当前只有上面的粗粒度近邻，人物蒙版仍以手绘为主） |

pub mod cache;
pub mod face_parsing;
pub mod full_parsing;
pub mod human_parsing;
pub mod mask;

pub use cache::{fingerprint, global as global_cache, PerceptionCache, PerceptionKey};
pub use full_parsing::{
    clear_full_parse_cache, full_parse_cache_stats, parse_full_image, parse_full_image_cached,
    FullParseKey, FullParsing, FULL_PARSE_CACHE_BUDGET_BYTES, FULL_PARSE_MAX_EDGE,
};
pub use human_parsing::{parse, parse_full_body_schp, CoverageReport, Parsing};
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
