# ROUND3_SKIN_DETAILS_REPORT — Skin Details 真实人像效果验收报告

> 提交：`81b6352` · 测试文件：`src-tauri/tests/round3_skin_acceptance.rs` · 产物：`test-results/round3/skin/`

## 一、9 张多样化真实人像实测结果

| 场景 | 总耗时 | 融合像素 | 祛痘检出 / 修复 | 纹理保留率 (`keep_ratio`) | `skin-retouch-generator` 推理耗时 | AI 状态 |
| --- | --- | --- | --- | --- | --- | --- |
| `normal_frontal` | 18,179 ms | 216,549 | 86 / 223 | 0.759 | 474 ms | `Applied` |
| `acne_side` | 5,190 ms | 58,884 | 38 / 144 | 0.816 | 350 ms | `Applied` |
| `oily_sweat` | 1,081 ms | 41,611 | 0 / 0 | 0.766 | 339 ms | `Applied` |
| `pores_closeup_oily` | 6,565 ms | 391,233 | 127 / 187 | 0.716 | 431 ms | `Applied` |
| `normal_frontal_15` | 4,599 ms | 122,842 | 19 / 67 | 0.761 | 410 ms | `Applied` |
| `rough_texture` | 3,416 ms | 454,583 | 0 / 0 | 0.728 | 464 ms | `Applied` |
| `hardlight` | 5,931 ms | 143,819 | 40 / 113 | 0.758 | 394 ms | `Applied` |
| `skintone_african` | 5,347 ms | 288,449 | 4 / 7 | 0.737 | 465 ms | `Applied` |
| `skintone_southasian` | 4,424 ms | 180,726 | 11 / 36 | 0.744 | 421 ms | `Applied` |
