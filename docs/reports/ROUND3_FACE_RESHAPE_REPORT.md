# ROUND3_FACE_RESHAPE_REPORT — Face Reshape 多角度实测验收报告

> 提交：`6464b4a` · 测试文件：`src-tauri/tests/round3_face_acceptance.rs` · 产物：`test-results/round3/face/`

## 一、5 类场景 × 3 档强度实测汇总（15 组全通过）

| 场景 | 档位 (`slim`) | 耗时 | `applied_scale` | `min_area` | `max_area` | `flips` | `max_disp_ratio` | 背景角像素 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `frontal` | light / medium / strong | 72 / 73 / 74 ms | 1.000 | 0.604 / 0.625 / 0.559 | 1.068 / 1.151 / 1.233 | 0 | 0.0255 / 0.0562 / 0.0868 | 恒等 |
| `side_profile` | light / medium / strong | 19 / 17 / 17 ms | 1.000 | 0.720 / 0.526 / 0.588 | 1.276 / 1.608 / 1.653 | 0 | 0.0255 / 0.0562 / 0.0868 | 恒等 |
| `lowlight_profile` | light / medium / strong | 12 / 11 / 11 ms | 1.000 | 0.925 / 0.834 / 0.744 | 1.060 / 1.133 / 1.205 | 0 | 0.0255 / 0.0562 / 0.0868 | 恒等 |
| `glasses` | light / medium / strong | 109 / 103 / 104 ms | 1.000 | 0.749 / 0.586 / 0.520 | 1.733 / 1.761 / 1.788 | 0 | 0.0255 / 0.0562 / 0.0868 | 恒等 |
| `occlusion_hand` | light / medium / strong | 92 / 92 / 92 ms | 1.000 | 0.558 / 0.589 / 0.524 | 1.314 / 1.328 / 1.380 | 0 | 0.0255 / 0.0562 / 0.0868 | 恒等 |
