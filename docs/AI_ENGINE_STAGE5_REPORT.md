# LUMI RETOUCH 阶段 5 验收报告：一键精修整合

- 验收日期：2026-12-02
- 对应任务书：阶段 5「一键精修整合」
- 基线：阶段 4 提交 `95ba7cf`
- 结论：**结构指标通过；真人视觉验收未进行**。

## 1. 本阶段发现并修掉的真实不一致

审计一键精修链路（前端 `OneClickPanel` → `detect_faces` → `analyze_beauty` → `analyze_retouch` → `buildOneClickPlan` → `plan_face_shape` / `plan_body_shape` → `applyExternalParams` 一条撤销记录）发现：

- 磨皮与瘦脸已经真实参与一键精修；
- **瘦身必须先在「手动调整 → 高级设置 → 人物选区」手绘整个人**，否则前端直接提示「未绘制人物选区，本次未执行瘦身」——而阶段 4 已经让管线和瘦身计划具备「自动人物近似蒙版」能力。结果是：普通用户按「一键精修」永远得不到瘦身，与阶段 4 的能力不一致。

修复：

1. 新增 `src-tauri/src/ai_engine/body/one_click.rs::plan_body_shape_with_auto_mask()`：
   - 有手绘人物选区 → 用手绘（不变）；
   - 没有 → 用阶段 4 的 `segmentation::build_auto_subject_mask()`（整图人像近似解析，无新模型/新许可）；
   - 自动蒙版为空（找不到人物）→ 如实跳过并给出原因「未绘制人物选区，且自动人物识别未找到可用人物」；
   - 使用自动蒙版时 notes 首条写明「人物选区由整图人像近似解析自动生成（非手绘）；多人、小人物或复杂背景请改用手绘人物选区」。
2. `src-tauri/src/commands/shape_plan.rs` 的 `plan_body_shape` 命令改为调用该函数；去掉「空选区直接跳过」的旧分支。
3. 前端 `OneClickPanel` 不再在缺少手绘选区时一刀切跳过瘦身，而是照常向后端请求计划；后端判定不能瘦时如实提示，并在原因涉及「蒙版/选区/人像」时保留「去涂人物选区」引导按钮。

没有新增功能、没有改默认参数、没有改磨皮/瘦脸算法。

## 2. 真实照片验收数据

测试文件：`src-tauri/tests/stage5_oneclick.rs`（3 个用例，36.6s），素材为真实照片（`test-assets/`）。

### 2.1 一键精修「自然」档：磨皮 + 瘦脸同时生效（`skin-v3/real/acne-side-02-sedef94.jpg`）

| 指标 | 数值 |
| --- | --- |
| 美肤处理皮肤像素 | 144,759 |
| 瘦脸 applied_scale | 1.000（未被压强度） |
| 瘦脸最大位移比 | 0.0479（约 5.5px，可见但克制） |
| 降级 | 否 |
| 伪影扫描 | introduced=1、blockiness=0.996、无截缝警告 |

### 2.2 一键精修「自然」档：无手绘蒙版也能瘦身（`ai-suite/body_standing_01.jpg`）

| 指标 | 数值 |
| --- | --- |
| 自动瘦身计划 | 非空：waist −12 / hips −9 / thighs −8 / arms −7 / shoulders −3 / calves −5 |
| 计划来源 | `notes` 明示「自动近似解析（非手绘）」 |
| 瘦身改到像素 | 193,586 |
| 最大位移比 | 0.0044 |
| 伪影扫描 | introduced=0、displaced=263、blockiness=1.020 |
| 重复渲染 | 逐像素一致（测试断言） |

### 2.3 没有人物时必须跳过而不是乱瘦

纯色 320×240 图 + 空选区 → 计划 `skipped=true`、shape 全 0、notes 含「人物」原因（测试 `one_click_body_plan_is_neutral_when_no_person_is_found`）。

## 3. 链路现状（一键精修执行顺序）

1. `detect_faces`：预热人脸检测（没有检测结果时美肤参数会被引擎跳过，所以必须先跑）；
2. `analyze_beauty` + `analyze_retouch(std)`：逐脸真实指标与建议；
3. `buildOneClickPlan`（TS）：美肤字段 + 影调参数，含「不静默覆盖用户手改」的 kept/conflicts 规则；
4. `plan_face_shape`：按档位/强度生成瘦脸参数；`plan_body_shape`：**现在无手绘蒙版时会自动生成**；
5. `guardOneClickShapes`：瘦脸/瘦身也遵守「手改保留 / 首次需确认」；
6. `applyExternalParams`：一次写入、一条撤销记录；`commit` 后走统一渲染管线（预览/导出同一管线）。

## 4. 已知限制（如实）

1. **自动人物蒙版是近似**：MediaPipe Selfie 单模型的整图扩展，多人/小人物/复杂背景会漏或误；此类照片一定要手绘人物选区。没有引入专用人体分割模型（权重许可与网络获取仍未解决）。
2. **无 AI 姿态点**：大幅扭转、坐姿、遮挡下瘦身会降级或封顶（本次 body 计划 notes 出现「存在遮挡，瘦身强度封顶 40」「轮廓级瘦身，非姿态模型驱动」）。
3. **一键精修的瘦身只对「能看到身体」的照片有意义**：半身照/大头照会自动跳过（原因如实显示），不会把照片硬拉变形。
4. **伪影扫描的结构警告可能误报**（形变位移），阶段 3/4 已说明；本阶段数据 introduced 0–1，无块状伪影。
5. **真人视觉验收未进行**：数据与对照图只能证明「真实执行且结构正常」，观感需真人确认。

## 5. 验收状态

| 任务书要求 | 状态 | 证据 |
| --- | --- | --- |
| 一键精修真实串起磨皮/瘦脸/瘦身 | ✅ | 真实照片，美肤 144,759px + 瘦脸 applied 1.0 + 瘦身 193,586px |
| 无需先手绘也能用 | ✅ | 自动人物蒙版计划 + 真实全身照 |
| 保护结果 / 不静默覆盖用户手改 | ✅ | `guardOneClickShapes`（既有）+ 本阶段未改规则 |
| 可撤销 | ✅ | 一条参数写入 = 一条撤销记录（既有） |
| 预览与导出一致 | ✅ | 同一 `render_with_report` 管线 |
| 默认参数自然 | ✅ | 自然档位移 5.5px、瘦身 0.0044、无塑料感指标恶化 |
| 无伪影（结构） | ⚠️ 部分 | 块状 0.996–1.020；形变接缝警告可能误报 |
| 真人视觉验收 | ⛔ 未进行 | 须真人放大查看 |

结论：**结构指标通过；人工视觉验收未进行**；不宣称商业级。

## 6. 复跑方式

```bash
cd src-tauri
cargo test --test stage5_oneclick -- --nocapture --test-threads=1   # 约 37s
cargo test --lib                                                    # 729 passed
```

前端：`pnpm exec tsc --noEmit && npx vitest run`（231 passed / 1 skipped）。
