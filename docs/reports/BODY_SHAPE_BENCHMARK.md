# BODY_SHAPE_BENCHMARK — Body Shape 升级基准报告

> 阶段三交付物 · 测试文件：`src-tauri/tests/body_pose_upgrade.rs`

## 一、架构升级

- 在 `src-tauri/src/ai_engine/body/one_click.rs` 新增 `plan_body_shape_with_pose`，并在 `commands/shape_plan.rs` 接入 `MediaPipePoseProvider`（`pose_landmarker_full.task` 33 点关键点 + `output_segmentation_mask: true`）。
- 在 `src-tauri/src/ai_engine/body/deformation.rs` 新增 `pose_centers_from_analysis` 与 `build_field_with_pose`，使用真实肩/肘/髋/膝/踝关键点动态计算各部位高度中心与区域门控（`torso` / `arms` / `legs`），低置信度或核心躯干遮挡时自动跳过。

## 二、真实照片 A/B 对照实测

| 测试照片 | 分辨率 | 旧轮廓方案 (耗时 / 折叠) | 新 Pose + 分割方案 (耗时 / 折叠) | Pose 状态 |
| --- | --- | --- | --- | --- |
| `test-assets/ai-suite/body_standing_01.jpg` | `958 × 1275` | `6,755 ms` / `folds=0` | **`183 ms`** / `folds=0` | `Detected`, `usable_for_reshape=true` |
| `test-assets/ai-suite/body_rice_planting_01.jpg` | `1200 × 1800` | `8,778 ms` / `folds=0` | `8,435 ms` / `folds=0` | `Detected`, `usable_for_reshape=true` |
