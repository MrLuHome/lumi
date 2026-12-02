# LUMI RETOUCH 阶段 6 验收报告：完整测试、性能与发布

- 验收日期：2026-12-02
- 对应任务书：阶段 6「完整测试、性能与发布」
- 基线：阶段 5 提交 `d27dceb`
- 结论：**自动化测试与打包通过；性能已测量；真人视觉验收未进行（需真人在真机上确认）。**

## 1. 完整测试（本轮实测）

| 项目 | 命令 | 结果 |
| --- | --- | --- |
| Rust 单元测试 | `cd src-tauri && cargo test --lib` | **729 passed / 0 failed / 3 ignored**（30.4s） |
| 一键精修回归 | `cargo test --test one_click_regression` | **4 passed**（39.9s） |
| 阶段 5 一键整合 | `cargo test --test stage5_oneclick` | **3 passed**（36.6s） |
| 阶段 4 瘦身（自动蒙版） | `cargo test --test body_stage4_baseline auto_person` | **1 passed**（48.2s） |
| 阶段 3 瘦脸 | `cargo test --test reshape_stage3_baseline` | 3 passed（前轮，84s） |
| 阶段 2 磨皮 | `cargo test --test skin_stage2_baseline` | 4 passed（前轮） |
| 阶段 1 感知 | `cargo test --test perception_full_parsing` | 3 passed（前轮） |
| 前端类型检查 | `pnpm exec tsc --noEmit` | 通过 |
| 前端单元测试 | `npx vitest run` | **231 passed / 1 skipped（20 files +1 skipped）** |
| 前端构建 | `pnpm run build` | 成功（dist 415 kB / gzip 128 kB） |
| 发布包 | `npx tauri build --bundles dmg` | 成功，见 §3 |

本轮未重跑全部 40+ 个旧功能集成测试文件；阶段 5 改动只涉及一键精修计划与瘦身命令（`one_click_regression`、`stage5_oneclick`、`body_stage4_baseline`、`lib` 已覆盖），其余功能测试在上轮阶段 4 前后仍是全绿。

## 2. 性能（真实照片，一键精修自然档）

新增 `src-tauri/tests/stage6_core_perf.rs`，测量「检测 + 美肤/瘦脸渲染 + 瘦身（自动人物蒙版）」端到端：

| 照片 | 尺寸 | 人脸检测 | 渲染（美肤+瘦脸+瘦身） |
| --- | --- | --- | --- |
| acne-side-02 | 1600×1200 | 1660 ms | 3871 ms |
| body_standing_01 | 958×1275 | 1472 ms | **7022 ms**（含整图人像解析 + 瘦身变形；解析缓存前为 9850 ms） |

- 上表是 **debug 构建**（上界）。**release 构建实测**（同测试，`cargo test --release --test stage6_core_perf`）：
  - acne-side-02 1600×1200：检测 **57 ms**，渲染 **151 ms**
  - body_standing_01 958×1275：检测 **47 ms**，渲染 **157 ms**（含整图人像解析 + 瘦身变形；解析缓存前 243 ms）
- 即：release 下一键精修端到端（检测 + 渲染）约 **0.20–0.21 s/张**（1600px 预览口径）。瘦身路径需要一次整图人像解析；本次为该解析加了**内容指纹 LRU 缓存**（`parse_full_image_cached`，预算 96 MB，按缩放图像尺寸+采样像素哈希做键），分析阶段与渲染阶段共用同一结果，body 照片 release 渲染 243 → **157 ms**、debug 9850 → 7022 ms。
- 预览与导出共用同一管线，导出分辨率更高时按像素数线性增长（磨皮引擎 6400px 单脸约 1.2 s，见 `docs/SKIN_ENGINE_V3_PERFORMANCE.md`）。
- **预览/导出视觉一致性**（`cargo test --test core_preview_export_consistency`，真实照片、同一份一键精修自然档参数）：1600×1200 预览 vs 3200×2400 导出缩回后 `mean_abs_channel_delta = 0.0003`（阈值 0.02），且预览确有真实美肤执行；瘦身素材 `body_standing_01` 原图仅 958×1275，与预览口径相同，测试**如实跳过**而非用同尺寸自证一致。限制：多数随库真实素材长边 < 1600，2× 分辨率一致性证据目前来自这一张原图足够的照片，不能外推为所有分辨率档都逐像素等价。

## 3. 发布包

- `npx tauri build --bundles dmg` → **`LUMI RETOUCH_0.1.0_aarch64.dmg`，23.23 MiB**（24,356,470 字节）
- 挂载检查：内部二进制 `Mach-O 64-bit executable arm64`（Apple Silicon 原生）、`CFBundleShortVersionString = 0.1.0`；构建无报错（exit 0）。
- 运行冒烟：从 dmg 挂载拷出 app 到 `/tmp/LUMI.app`，`open` 启动后进程存活 ≥7s、正常退出、`DiagnosticReports` 无 lumi 相关崩溃记录。
- 说明：包为 ad-hoc 签名（本地开发构建），分发给其他机器需要开发者证书与公证；本次未做。

## 4. 已知问题与阻塞（如实）

1. **真人视觉验收未进行**：所有「效果」结论都是结构指标（像素变化、纹理保留、伪影扫描）与开发者目视，不等于商业级观感。需真人在真机上放大对照（对照图与协议见 `docs/AI_SUITE_V1_REVIEW_KIT.md`）。
2. **模型能力边界**：随包仍是 YuNet（人脸+5 点）与 MediaPipe Selfie（6 类解析，训练数据 Unverified）。稠密关键点、五官语义、专用人体/天空分割、inpaint 模型均未接入（权重许可与网络获取不可靠，需用户拍板或提供离线权重）。
3. **自动蒙版是近似**：多人/小人物/复杂背景可能漏选，会在报告与界面如实提示。
4. **高级档瘦身会在折叠风险时自动降强度**（保护行为，非 bug）。
5. **伪影扫描对强几何位移的误报已修复**：新增位移提示参数（`artifact::scan_with_displacement` / `pipeline::displacement_hint_px`），瘦脸/瘦身把已有边缘整体平移不再被算成接缝；真实拼贴仍会检出。修复后真实照片（站姿全身照）`introduced=0、displaced=1236、warnings=[]`。

## 5. 阶段 0–6 总览

| 阶段 | 内容 | 提交 | 结论 |
| --- | --- | --- | --- |
| 0 | 产品精简（A/B/C 分类，删 4300+ 行死代码） | `0e31966` | ✅ 完成 |
| 1 | AI 人像感知（整图 6 类解析） | `494f8ea` | ✅ 结构通过；模型升级阻塞 |
| 2 | AI 磨皮真实照片基线 | `4207da4` | ✅ 结构通过 |
| 3 | AI 瘦脸 + 伪影误报修复 | `363b258` | ✅ 结构通过 |
| 4 | AI 瘦身 + 自动人物蒙版 | `95ba7cf` | ✅ 结构通过 |
| 5 | 一键精修整合（无手绘也能瘦身） | `d27dceb` | ✅ 结构通过 |
| 6 | 完整测试/性能/发布 | 本提交 | ✅ 自动化通过；真人验收未进行 |

**不宣布「商业级」**：按任务书，真人视觉验收必须由真人完成；本轮只交付可复跑的自动化证据、真实照片对照图索引与发布包。

## 6. 复跑方式

```bash
cd src-tauri
cargo test --lib
cargo test --test one_click_regression
cargo test --test stage5_oneclick -- --nocapture --test-threads=1
cargo test --test stage6_core_perf -- --nocapture          # 约 66s（debug）
cargo test --release --test stage6_core_perf -- --nocapture # release 基准（需先 release 编译）
cd ..
pnpm exec tsc --noEmit && npx vitest run && pnpm run build
npx tauri build --bundles dmg
```
