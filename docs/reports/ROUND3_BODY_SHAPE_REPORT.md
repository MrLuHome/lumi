# ROUND3_BODY_SHAPE_REPORT — Body Shape Pose 驱动报告

> 提交：`febc20f` · 核心模块：`src-tauri/src/ai_engine/body/{one_click.rs, deformation.rs, mod.rs}`

## 一、修复与升级内容

1. 消除 `deformation.rs` 中 `apply_legs` 硬编码 `0.53` 比例问题，改为使用 `PoseBodyCenters.hips` 与 `gate_legs`。
2. `body/mod.rs` 新增 `apply_body_protected_with_pose` 入口，将 `PoseBodyAnalysis` 透传至 `build_field_with_pose`。
3. `commands/shape_plan.rs` 移除 `.ok()` 吞错，使用 MediaPipe Pose 33 点关键点、`region_gates` 与人体分割掩膜驱动身材规划，低置信度/遮挡时自动跳过并记录原因。

## 二、真实照片对照实测（`body_pose_upgrade`）

- `test-assets/ai-suite/body_standing_01.jpg`（`958×1275`）：旧方案 `6,753 ms`（`folds=0`） → 新 Pose + 分割方案 **`183 ms`**（`folds=0`，`pose_status=Detected`, `usable_for_reshape=true`）。
- `test-assets/ai-suite/body_rice_planting_01.jpg`（`1200×1800`）：旧方案 `8,799 ms`（`folds=0`） → 新 Pose + 分割方案 `8,488 ms`（`folds=0`，`pose_status=Detected`, `usable_for_reshape=true`）。
