# FACE_RESHAPE_BENCHMARK — Face Reshape 质量验收报告

> 阶段四交付物 · 测试文件：`src-tauri/tests/reshape_pipeline.rs` & `face_reshape::tests`

## 一、调用链与保护机制

`MediaPipe Face Landmarker (478 pts)` / `FaceIntelligence` → `face_reshape::contour::analyze_face_contour` → 三角剖分形变网格 + 质量门局部回退（`MIN_AREA_RATIO = 0.52`、`MAX_AREA_RATIO = 1.80`、`MAX_DISPLACEMENT_RATIO = 0.26`）→ 背景零位移保护。

## 二、实测指标

- `face_reshape::tests`：**5/5 通过**（0.02s）：`applied_scale = 1.000`，`min_area_ratio = 0.592`，`max_area_ratio = 1.411`，`maxDisplacementRatio = 0.119`，翻转 `0`。
- `reshape_pipeline`：**3 passed, 1 ignored (`12mp perf`)**（0.06s）：`min_area_ratio = 0.529`，`max_area_ratio = 1.389`，`maxDisplacementRatio = 0.065`，翻转 `0`，背景像素保持恒等，手动推拉笔触严格隔离在选区内。
