# ROUND3_PACKAGING_REPORT — macOS 干净环境打包验收报告

> 提交：`0fb7c74` · 校验日志：`test-results/round3/packaging/packaging_verify.txt`

## 一、构建与资源统计

- **Release 构建**：`pnpm tauri build --bundles app`（2m 11s）
- **应用包**：`src-tauri/target/release/bundle/macos/LUMI RETOUCH.app`（**534.86 MiB** / 磁盘 `535M`）
- **随包资源体积**：**543,596,544 Bytes**（< 3GB 上限 `3,221,225,472 Bytes`）
- **包内校验**：8 个生产模型全部通过包内独立 SHA256 校验，`libonnxruntime.1.32.0.dylib` 与 `perception_worker` 均已就位并完成自检。
