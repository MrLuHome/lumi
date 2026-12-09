//! 统一 AI 模型执行状态与追踪报告。
//!
//! 用于 `skin_onnx`、`blemish_onnx`、`face_parsing`、`face_reshape`、`body_pose`
//! 等全部生产 AI 调用链，禁止模型加载/推理失败时静默返回成功。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AiExecutionStatus {
    Applied,
    TraditionalFallback,
    ModelUnavailable,
    ModelLoadFailed,
    InferenceFailed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiExecutionReport {
    pub feature: String,
    pub model_id: Option<String>,
    pub model_version: Option<String>,
    pub status: AiExecutionStatus,
    pub inference_ms: Option<u64>,
    pub input_width: u32,
    pub input_height: u32,
    pub processed_pixels: u64,
    pub fallback_reason: Option<String>,
    pub error_message: Option<String>,
}

impl AiExecutionReport {
    pub fn applied(
        feature: &str,
        model_id: &str,
        model_version: &str,
        inference_ms: u64,
        input_width: u32,
        input_height: u32,
        processed_pixels: u64,
    ) -> Self {
        Self {
            feature: feature.to_string(),
            model_id: Some(model_id.to_string()),
            model_version: Some(model_version.to_string()),
            status: AiExecutionStatus::Applied,
            inference_ms: Some(inference_ms),
            input_width,
            input_height,
            processed_pixels,
            fallback_reason: None,
            error_message: None,
        }
    }

    pub fn fallback(
        feature: &str,
        model_id: Option<&str>,
        reason: impl Into<String>,
        input_width: u32,
        input_height: u32,
        processed_pixels: u64,
    ) -> Self {
        Self {
            feature: feature.to_string(),
            model_id: model_id.map(str::to_string),
            model_version: None,
            status: AiExecutionStatus::TraditionalFallback,
            inference_ms: None,
            input_width,
            input_height,
            processed_pixels,
            fallback_reason: Some(reason.into()),
            error_message: None,
        }
    }

    pub fn unavailable(
        feature: &str,
        model_id: &str,
        message: impl Into<String>,
        input_width: u32,
        input_height: u32,
    ) -> Self {
        Self {
            feature: feature.to_string(),
            model_id: Some(model_id.to_string()),
            model_version: None,
            status: AiExecutionStatus::ModelUnavailable,
            inference_ms: None,
            input_width,
            input_height,
            processed_pixels: 0,
            fallback_reason: None,
            error_message: Some(message.into()),
        }
    }

    pub fn load_failed(
        feature: &str,
        model_id: &str,
        message: impl Into<String>,
        input_width: u32,
        input_height: u32,
    ) -> Self {
        Self {
            feature: feature.to_string(),
            model_id: Some(model_id.to_string()),
            model_version: None,
            status: AiExecutionStatus::ModelLoadFailed,
            inference_ms: None,
            input_width,
            input_height,
            processed_pixels: 0,
            fallback_reason: None,
            error_message: Some(message.into()),
        }
    }

    pub fn inference_failed(
        feature: &str,
        model_id: &str,
        model_version: Option<&str>,
        message: impl Into<String>,
        input_width: u32,
        input_height: u32,
    ) -> Self {
        Self {
            feature: feature.to_string(),
            model_id: Some(model_id.to_string()),
            model_version: model_version.map(str::to_string),
            status: AiExecutionStatus::InferenceFailed,
            inference_ms: None,
            input_width,
            input_height,
            processed_pixels: 0,
            fallback_reason: None,
            error_message: Some(message.into()),
        }
    }

    pub fn skipped(
        feature: &str,
        model_id: Option<&str>,
        reason: impl Into<String>,
        input_width: u32,
        input_height: u32,
    ) -> Self {
        Self {
            feature: feature.to_string(),
            model_id: model_id.map(str::to_string),
            model_version: None,
            status: AiExecutionStatus::Skipped,
            inference_ms: None,
            input_width,
            input_height,
            processed_pixels: 0,
            fallback_reason: Some(reason.into()),
            error_message: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn execution_report_serializes_with_camel_case() {
        let r = AiExecutionReport::applied("skinRetouch", "skin-retouch-generator", "1.0.0", 420, 1000, 1500, 337_409);
        let v = serde_json::to_value(&r).unwrap();
        assert_eq!(v["status"], "applied");
        assert_eq!(v["modelId"], "skin-retouch-generator");
        assert_eq!(v["inferenceMs"], 420);
        assert_eq!(v["processedPixels"], 337_409);
    }
}
