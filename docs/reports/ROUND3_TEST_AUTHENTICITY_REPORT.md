# ROUND3_TEST_AUTHENTICITY_REPORT — 测试体系真实性修复报告

> 提交：`fb91ba8` · 配置文件：`package.json`

## 一、静默跳过清理

已将 `skin_onnx.rs`、`blemish_onnx.rs`、`skin_mask_ab.rs`、`artifact_pipeline.rs` 中缺失模型或测试素材时的 `return;` 替换为显式 `assert!` / `expect`。

## 二、统一测试入口与实测结果

| 命令 | 测试目标 | 结果 |
| --- | --- | --- |
| `pnpm test` | 前端单元测试（Vitest） | 19 passed / 1 skipped（215 passed / 1 skipped） |
| `pnpm test:ai` | `ModelManager` + `onnx` + `beauty_skin_model` | 29 passed / 0 failed / 0 skipped |
| `pnpm test:photos` | `skin_mask_ab` + `artifact_pipeline` + `body_pose_upgrade` | 9 passed / 0 failed |
| `pnpm test:packaging` | macOS `.app` 包内 8 模型 SHA256 + Worker 校验 | PASSED |
| `pnpm test:gui` | `StudioShell.test.ts` | 3 passed / 0 failed |
