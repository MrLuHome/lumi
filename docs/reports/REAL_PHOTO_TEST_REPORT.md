# REAL_PHOTO_TEST_REPORT — 真实人像测试汇总报告

> 阶段二至阶段五实测数据汇总 · 分支 `feature/lumi-2.0-redesign`

## 一、测试素材覆盖（`test-assets/`）

- `test-assets/skin-v3/real/`：16 张真实人像（涵盖正面、侧脸、痘肌、油光、毛孔特写、粗纹理、眼镜、强光、暗光、手部遮挡、非洲裔/南亚裔肤色）。
- `test-assets/ai-suite/`：全身站立（`body_standing_01.jpg`）、动态弯腰（`body_rice_planting_01.jpg`）、露齿笑（`teeth_smile_01.jpg`）、胡须男性（`bearded_man_01.jpg`）等。

## 二、实测结果

| 测试套件 | 测试数 | 通过 | 失败 | 忽略 | 核心实测数据 |
| --- | --- | --- | --- | --- | --- |
| `model_registry::manager::tests` | 3 | 3 | 0 | 0 | 8 个生产模型 SHA256 与 `<3GB` 校验通过 |
| `onnx` 集成测试 | 18 | 18 | 0 | 0 | `SkinGenerator` 556ms (`337,409 px`)；`Blemish` 5,799ms (`detected=65, repaired=194`) |
| `beauty_skin_model` | 8 | 8 | 0 | 0 | 1.57s |
| `skin_mask_ab` (3 张真实人像) | 1 | 1 | 0 | 0 | 头发/嘴唇渗漏均值 `0.00` (44.89s) |
| `reshape_pipeline` | 4 | 3 | 0 | 1 | `min_area_ratio=0.529`, `max_area_ratio=1.389`, `flips=0` |
| `body_pose_upgrade` (2 张全身/弯腰图) | 1 | 1 | 0 | 0 | `body_standing_01`: 183ms (`folds=0`); `body_rice_planting_01`: 8,435ms (`folds=0`) |
| `pnpm test` (Vitest) | 216 | 215 | 0 | 1 | 19 passed, 1 skipped (`s1_2_plan_bridge`) |
