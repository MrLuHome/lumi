# AI_PIPELINE_AUDIT — LUMI RETOUCH 2.0 AI 管线与测试真实性审计

> 阶段二交付物 · 分支 `feature/lumi-2.0-redesign`

## 一、静默跳过清理结果

已清理以下测试在缺失模型时的静默 `return;` 逻辑，改为显式断言失败：
- `src-tauri/src/ai_engine/retouch/skin_onnx.rs`：`onnx_skin_generator_runs_on_real_portrait`
- `src-tauri/src/ai_engine/retouch/blemish_onnx.rs`：`onnx_blemish_repairs_real_acne_portrait`
- `src-tauri/tests/skin_mask_ab.rs`：`skin_mask_ab_real_photos`

## 二、统一验收命令（`package.json`）

- `pnpm test`：前端单元测试（20 文件，19 passed / 1 skipped，215 passed / 1 skipped）
- `pnpm test:ai`：模型校验 + 全部 ONNX 真实推理 + 皮肤模型集成测试（3 + 18 + 8 = **29 项全部通过**，0 跳过）
- `pnpm test:photos`：真实照片皮肤分区 A/B 与真实人像测试
- `pnpm test:packaging`：macOS `.app` 安装包资源与 Worker 完整性校验
