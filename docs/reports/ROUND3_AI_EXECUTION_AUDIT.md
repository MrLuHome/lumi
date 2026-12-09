# ROUND3_AI_EXECUTION_AUDIT — AI 生产链路执行状态与错误分类审计

> 提交：`eb863dd` · 核心模块：`src-tauri/src/ai_engine/execution.rs`

## 一、修复的静默回退与吞错问题

1. **统一执行状态类型**：新增 `AiExecutionStatus`（`Applied` / `TraditionalFallback` / `ModelUnavailable` / `ModelLoadFailed` / `InferenceFailed` / `Skipped`）与 `AiExecutionReport`（包含 `feature`, `modelId`, `modelVersion`, `status`, `inferenceMs`, `inputWidth`, `inputHeight`, `processedPixels`, `fallbackReason`, `errorMessage`）。
2. **`skin_onnx.rs` & `blemish_onnx.rs`**：加载前强制经 `manager::verify_model` 校验存在性与 SHA256，区分 `ModelUnavailable`、`ModelLoadFailed`（SHA256 不匹配 / ORT 初始化 / 会话创建失败）与 `InferenceFailed`；`execute_ai_skin_retouch` 与 `execute_blemishes_onnx` 直接产出 `AiExecutionReport`。
3. **`blemish.rs` & `retouch/mod.rs`**：回退传统算法时显式写入 `TraditionalFallback` 与 `fallbackReason`，绝不伪装为 AI 成功。
4. **`commands/shape_plan.rs`**：移除 `MediaPipePoseProvider::detect(...).ok()` 吞错，无手绘选区且 Pose 推理失败时直接返回明确错误；有手绘选区时显式标记 `TraditionalFallback`。
5. **实测追踪日志**：[model_execution_reports.json](../../test-results/round3/model_execution/model_execution_reports.json) 记录了 9 张真实人像的 `Applied` 状态、`modelId`、`inferenceMs`（339–474ms）与 `processedPixels`。
