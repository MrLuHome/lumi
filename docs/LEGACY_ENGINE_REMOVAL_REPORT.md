# LUMI 旧引擎移除报告（LEGACY ENGINE REMOVAL REPORT）

> 强制依据：项目方 2026-12-04《旧技术淘汰与新引擎直接替换强制要求》。
> 执行计划：`docs/LEGACY_ENGINE_ELIMINATION_PLAN.md`（四类处置总表与 S1–S7 删除台账）。
> 本文件为**滚动台账**：每阶段完成后追加一节；S7 结束时出具最终版并据此宣布「旧引擎退出正式处理链路」。
> 状态：**进行中**（S0 已完成；S1 未开始）。最近更新：2026-12-04。

## 0. 当前结论（一句话）

截至本报告，**正式处理链路仍由旧引擎驱动**：S0 只完成上游移植取证与死代码清理；478 点/33 点/BiRefNet/ORT/GPUPixel 尚未接管任何正式入口。按计划 S1 起逐阶段接管并同批删除旧实现，S7 前不得宣布旧引擎已退出。

## 1. 台账汇总

| 阶段 | 状态 | 接管入口 | 删除文件数 | 删除代码行数 | 编译/测试 | 备注 |
|---|---|---|---|---|---|---|
| S0 基线 + 死代码批 | ✅ 完成 | 无（本轮只删死代码，不改变任何正式入口） | 0（修改 1） | **−158 行**（`retouch/smoothing.rs`） | `cargo check --lib` EXIT=0（51.64s）；`cargo test --lib` 见 §2.3 | 上游 6 项审计完成 |
| S1 感知层+运行时 | ⬜ 未开始 | faces / face_intelligence / reshape_capability / 分析阶段 | — | 预计 ~1,500（B13–B18） | — | 478/6类/BiRefNet/Pose 接管 |
| S2 GPUPixel 美颜 | ⬜ 未开始 | `apply_face_retouch` 美颜段 / relight / 预览 | — | 预计 ~2,300（B7/B8/B19） | — | 同批删除旧 CPU 美颜 |
| S3 BSS 磨皮 | ⬜ 未开始 | `run_skin_retouch` 同入口换内核 | — | 预计 ~3,900（B1/B2/B4/B9） | — | 真实照片须优于旧磨皮 |
| S4 478 瘦脸 | ⬜ 未开始 | `apply_face_reshape` | — | 预计 ~4,400（B11 + B3/B5/B6） | — | 正脸/侧脸/多人验收 |
| S5 BiRefNet+Pose 瘦身 | ⬜ 未开始 | `apply_body` | — | 预计 ~2,700（B12） | — | 背景/衣物保护验收 |
| S6 一键精修整合 | ⬜ 未开始 | `analyze_retouch`/preset/参数/UI | — | 预计 ~1,800（B10/B20） | — | 参数复用重解释，不并存两套 |
| S7 终验 | ⬜ 未开始 | 全链路 | — | 残项清零 | 盲测+全量回归 | 出具最终版本报告 |

> 行数为计划上限（按现有文件行数），实际以阶段 `git diff --stat` 为准。

## 2. S0 明细

### 2.1 S0 阶段性质

- 上游移植取证：GPUPixel / MediaPipe / BiRefNet / Bilateral Skin Smoothing / ONNX Runtime+CoreML 的编译、运行、真实推理、性能、许可、SHA 记录（见 `docs/UPSTREAM_PROJECT_AUDIT.md`）。
- **不接管任何正式入口**（按任务书 S0 要求不大规模修改旧引擎）。
- 本阶段唯一代码变更：清理已确认无调用的死代码（属于淘汰令「效果差且无保留价值 / 伪实现」类）。

### 2.2 已删除代码

| 对象 | 路径:行号（删除前） | 删除行数 | 删除理由 | 调用取证 | 结果 |
|---|---|---|---|---|---|
| 旧引导滤波磨皮 `smooth_skin` + `crop_plane` | `src-tauri/src/ai_engine/retouch/smoothing.rs:13-125` | 含 4 个失效 import 共 **158 行** | S1 起已被 `skin_engine::run_skin_retouch` 取代；注释自证「旧」；无任何调用 | `grep -rn "smooth_skin("` → 仅定义处；`crop_plane` 仅被 `smooth_skin` 调用 | 已删 |
| 无调用分析函数 `mean_skin_luma`、`texture_energy`（库版） | `smoothing.rs:163-198` | 含在上项内 | 无调用方；测试 `tests/beauty.rs:69` 为测试内同名局部函数，非库引用 | `grep -rn "mean_skin_luma"`、`"texture_energy"` → 仅定义 | 已删 |
| 保留项 | `line_smoothing`（`smoothing.rs`） | 保留 47 行（含新头注释） | 仍被 `retouch/eyes.rs:127` 使用（眼下细纹） | `grep -rn "line_smoothing"` → eyes.rs 调用 | 保留至 S4 随 `eyes.rs` 重写删除 |

### 2.3 验证

| 检查 | 命令 | 结果 |
|---|---|---|
| 编译 | `cargo check --lib` | ✅ `Finished dev profile ... in 51.64s`，EXIT=0（日志 `upstream/logs/cargo-check-legacy-deletion.log`） |
| 库单元测试 | `cargo test --lib` | ✅ **733 passed; 0 failed; 3 ignored; finished in 37.40s**，EXIT=0（日志 `upstream/logs/cargo-test-lib-legacy-deletion.log`） |
| 集成测试 | `cargo test` | S0 未全量执行（target/debug 为省磁盘重建中，且约 40 个集成测试引用旧 API 需随阶段迁移；S1 起每阶段必跑全量并记录） |
| 预览/导出一致性 | — | S0 未触碰渲染链路，无需回归；S1 起每阶段必跑 |
| 死代码重复引用检查 | `grep -rn "smooth_skin\|mean_skin_luma\|texture_energy" src/ tests/` | ✅ 无引用（仅保留函数自身） |

### 2.4 未接管/未删除（如实记录）

- 旧磨皮 `skin_engine`、旧瘦脸 `face_reshape`、旧瘦身 `body`、旧分割 `segmentation`、旧美颜 `tone/neutral_gray/relight`、旧加载器 `cpu_tract`/`ai/model.rs` 全部**仍在正式链路**，按 §1 计划在 S1–S6 分阶段接管后删除。
- 未保留任何新旧双引擎开关。

## 3. S1–S7 待填明细（模板）

> 每阶段完成后按以下结构追加，字段与 `docs/LEGACY_ENGINE_ELIMINATION_PLAN.md` §7 一致。

### S1 — AI 感知层 + 统一运行时（未开始）

- 新增文件：
- 修改文件：
- 删除文件（路径 + 行数 + 调用取证）：
- 删除代码行数：
- 新技术接管的正式调用入口：
- 旧模块剩余依赖：
- 旧模型剩余引用：
- 编译/测试结果：
- 真实照片验收（478/6 类/BiRefNet/Pose，图 + 指标 + 后端 + 耗时）：
- 预览/导出一致性：
- 回滚 tag：
- 遗留问题：

## 4. 最终验收条件（S7 出具）

1. 任务书要求的新技术（MediaPipe 478/33/6 类、BiRefNet、BSS、GPUPixel、ORT）全部接入**正式入口**，且真实照片证据齐全。
2. `grep -rn` 旧引擎入口/旧模块/旧模型注册 → 0 命中（注释除外），或命中处仅为新实现的命名残留且已说明。
3. `cargo test` 全绿；预览/导出一致性、RAW/ICC/项目文件回归通过。
4. 本台账汇总删除行数、删除文件、接管入口、残留依赖（必须为 0）。
5. 不存在 `LegacyX`/`NewX` 双方案、旧算法失败回退、双套参数、双管线。
