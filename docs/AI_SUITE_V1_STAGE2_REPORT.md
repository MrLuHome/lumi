# LUMI RETOUCH · 14 项能力建设 · 阶段 2 报告（AI 修复）

- 基线 HEAD（阶段 2 开始前）：`695e437` 之前的 `604c4f7` 之前为阶段 1 完成态
- 阶段 2 提交：`604c4f7`（修复服务）、`e42ea80`（修复图层接入统一管线）、`695e437` + `7e597d2`（AI 修复面板）
- 报告日期：2026-12-01

## 1. 范围与结果

阶段 2 交付四项 AI 修复功能共用的一条真实链路：

```
前端画笔/点选（归一化坐标）
  → RepairSelection（MaskStroke/RepairPoint）
  → build_region_mask（归一化→像素，笔触线段光栅化、橡皮擦 subtract、反选 invert）
  → Inpainting Engine（Auto → Patch 平移合成；失败 → Fill 扩散填充）
  → 只写选区/羽化带内像素（选区外逐字节不变）
  → InpaintQuality 报告（filled_px/method_used/degraded/residual_score/boundary_gradient/max_outside_delta/warnings）
  → RepairLayer 存入 EditParams → 统一 RenderPipeline（预览与导出同一管线）
```

| 功能 | 状态 | 自动检测 | 手动选区 | 真实方法 | 说明 |
|---|---|---|---|---|---|
| ① 去路人 | Partial | ❌ Blocked（无模型） | ✅ | Patch / Fill | 能力表如实标注 `autoDetect=false` + 原因 |
| ② 祛纹身 | Partial | ❌ Blocked | ✅ | Patch / Fill | 皮肤蒙版仅用于提示，不冒充自动识别 |
| ③ 去胡渣 | Partial | ❌ Blocked | ✅ | Patch / Fill | 不宣称 AI 自动去胡渣 |
| ④ 消除穿帮 | Partial | ❌ Blocked | ✅ | Patch / Fill | 选区外像素保护经测试断言 |

**没有做的事**：没有写任何「自动识别路人/纹身/胡渣/穿帮」的假 UI；没有把椭圆蒙版、肤色阈值或整体提亮包装成 AI 检测；没有引入未经许可的模型。

## 2. 后端实现

### 2.1 Inpainting Engine（`src-tauri/src/ai_engine/inpaint/mod.rs`）

- 输入：`MaskBuffer`（通用蒙版，阶段 1 交付）+ `InpaintMethod{Auto,Patch,Fill,Model{model_id}}` + `strength` + `feather_px`。
- **Patch（结构感知平移合成）**：按连通域逐个处理；取选区**外侧**边界环（避免用被移除目标自身颜色）与 8 方向 × 距离倍数 [1.0,1.5,2.0] 的候选源做 SSD 匹配；源必须整块位于工作 ROI 内且不重叠选区；最优偏移平移复制。适合重复纹理（墙面、草地、条纹）。
- **修复 bug（本轮）**：工作 ROI 的上下文 pad 原为 `(span*2).clamp(16, 96)`，而候选源距离是组件 bbox 的 1.0–2.0 倍——选区稍大（bbox 对角线超过约 48px）时候选源必然落在 ROI 外，Patch **静默退化为扩散**（报告中能看到 `degraded=NoValidSource`）。pad 上界改为 512px 后，中等选区也能真正走到 Patch；`tests/inpaint_engine.rs` 7 passed、`repair_service` 5、`repair_pipeline` 3 回归通过。
- **Fill（扩散填充）**：Gauss-Seidel 调和插值，边界固定、由外向内 200 轮上限、max_change<1/4096 提前收敛。适合小面积、低频背景。
- **Model**：显式 `Degraded(ModelUnavailable)` 并真实执行 Patch，`method_used` 仍写真实方法；**UI 不得把降级结果标为 AI**。
- 保护区：写回只处理 `alpha>0` 的像素；`max_outside_delta` 恒 0，若被修改会写 warning。

### 2.2 管线接入（`src-tauri/src/image_engine/pipeline.rs`）

- `EditParams.repair_layers: Vec<RepairLayer>`（serde 默认空，旧工程文件兼容）。
- 渲染在人物蒙版/身材/背景之前执行修复（stage 0 审计推荐插点），`PipelineReport.repair` 返回逐层报告；单个图层失败不中断整图，写进 `warnings`。
- 预览与导出共用同一 `render_with_report`，参数一致。

### 2.3 IPC 与前端

- `commands/repair.rs`：`repair_capabilities` 返回真实能力表（autoDetect/manualSelection/methods/原因/限制）。
- `src/components/slim/RepairPanel.tsx`：四项功能 tab、能力提示、画笔/橡皮擦/撤销/清空、画笔大小/修复强度/羽化、方法下拉、反选、应用修复、图层启停删除、渲染 warnings 展示。
- 入口：TopBar「AI 修复」→ `SlimEntry = "oneclick" | "manual" | "repair"`。

## 3. 测试与证据

### 3.1 自动化测试

| 测试 | 内容 | 结果 |
|---|---|---|
| `cargo test --test repair_service` | 5 项：能力表诚实性、空选区拒绝、笔触修复+选区外逐像素不变、点选修复、四功能共用引擎 | ✅ 5 passed |
| `cargo test --test repair_pipeline` | 3 项：图层改变像素且选区外不变、多分辨率、空图层恒等 | ✅ 3 passed |
| `cargo test --lib` | 含 inpaint/mask/repair 单测 | ✅ 668+ passed |
| `npx vitest run` | 前端 | ✅ 191 passed / 1 skipped |

### 3.2 真实照片前后对比（诚实结论）

素材见 `test-assets/ai-suite/SOURCES.md`（7 张 Wikimedia Commons 真实照片，CC0 / CC BY / CC BY-SA，本地 gitignore）。

**案例：街景去路人**（`street_scene_01.jpg`，墨西哥瓦哈卡，CC BY-SA 2.0，Adam Jones）

- 操作：归一化笔刷圈选右侧行走路人（4 条笔触 + 头部点选），1600px 预览，`feather_px=2`。
- 结果：选区 98,016 px，填充 117,797 px，`method=diffusion`、`degraded=NoValidSource`、耗时 13.9 s；**选区外（羽化带以外）像素变化 0**，`max_outside_delta=0`。
- 目视：人已抹除，但填充区是**大片模糊色块**，墙面颗粒纹理丢失、边缘有轻微余光，属于「无模型扩散填充」的真实上限，不是可交付的最终质量。
- 证据图：`docs/assets/ai_suite/stage2/street_scene_01_remove_passerby.png`（左原图 / 右结果）。

**结论**：Patch 在重复纹理背景上可用（合成测试验证），但真实照片里人选在画面下缘时找不到可用源（候选超出画面/重叠选区），只能降级到扩散填充——背景纹理丰富时结果不合格。这是阶段 2 的真实限制：
（补充，见 §3.3 第 4 行）修复 ROI pad bug 后，中等大小的选区可以走到 Patch；但在**人群密集**场景里 Patch 会把邻近行人整块复制进选区——「换了一个人」而不是「去掉人」——所以去路人仍只在简单/重复纹理背景上可交付。

### 3.3 真实照片修复取证（2026-12-02 追加，`tests/stage2_visuals.rs`）

| 案例 | 操作 | 真实结果 | 目视结论（作者亲看） | 证据 |
|---|---|---|---|---|
| 背部大面积纹身 `tattoo_back_01.jpg` | 单点覆盖纹身主体（选区 45,645 px ≈ 图像 2.7%） | `method=diffusion`、`degraded=NoValidSource`、filled 51,153 px；note「选区较大：当前没有纹理修复模型…建议缩小选区或等待模型接入」 | **不可用**：整块区域变成模糊肤色抹痕，纹身细节与背部肌肉纹理丢失，一眼可见「涂糊」 | `docs/assets/ai_suite/stage2/tattoo_back_01_tattoo_orig_vs_repair.png` |
| 胡渣 `bearded_man_01.jpg` | 下颌两点（选区 39,915 px ≈ 2.3%） | 同上（diffusion 降级 + 大选区提示），filled 45,171 px | **不可用**：嘴部与胡渣区域被模糊抹平，嘴唇轮廓受损 | `docs/assets/ai_suite/stage2/bearded_man_01_beard_orig_vs_repair.png` |
| 海滩小杂物 `clutter_object_01.jpg` | 小目标点选（粉色浮标，选区 4,485 px ≈ 0.26%） | `method=patch`、无降级、filled 5,741 px | **近距离观察：不算可交付**（本行已修正早前过乐观的判断）——浮标区域被邻近纹理拼贴，放大后是肉眼可见的模糊抹痕，且周围是渔具/绳索等复杂结构，Patch 无法重建 | `docs/assets/ai_suite/stage2/clutter_object_01_object_orig_vs_repair.png` |
| 街景小面积路人 `passerby_street_01.jpg` | 两笔涂抹一名中景路人（选区 17,681 px ≈ 0.86%） | 修复 ROI pad 后 `method=patch`、无降级、filled 20,404 px | **不可用（诚实记录）**：选区被邻近行人纹理填满——等于把旁边一个人复制过来，看起来像「换了个人」而不是「去掉人」。人群密集场景必须依赖语义级修复模型 | `docs/assets/ai_suite/stage2/passerby_street_01_passerby_orig_vs_repair.png` |

**由此确定的真实能力边界（写入 UI 提示与验收矩阵）**：
1. **小面积**（约 < 图像 0.5%）且背景为**均匀/重复纹理**（墙面、干净地面、草地）时，Patch 可能可用；一旦背景是渔具/绳索/人群等复杂结构，即使目标很小也会露出拼贴或抹痕（`clutter_object_01` 实测即如此，已修正早前过乐观结论）。
2. **大面积**（纹身/胡渣/大物件）在没有纹理修复模型时**不可交付**：扩散填充只能得到模糊抹痕。产品文案不得暗示可以「AI 祛纹身/去胡渣」；选区超过图像 0.6% 时后端返回 `note`（管线转成 warning）明确提示「效果有限、建议缩小选区」。
3. 自动检测仍 Blocked；没有把肤色阈值/椭圆蒙版包装成「AI 自动识别」。
4. 以上结论全部来自真实照片实测图，不是合成数据；仍未做真人盲评。
- 自动检测 Blocked：仓库没有通过许可与 tract 契约闸门的分割/检测模型（tract 仅支持单输入 F32 NCHW 固定 shape）；
- 结构级修复需要 LaMa/MI-GAN 类模型，其训练数据许可仍待拍板（见阶段 0 模型审计）；
- 在模型拍板前，产品文案必须写「手动选区 + 传统修复（补丁/扩散）」，不能标「AI 自动去路人」。

## 4. 未完成 / 后续

1. 模型路径：等待训练数据许可口径拍板后再评估 MI-GAN/LaMa（权重许可明确但训练数据待核验）。
2. Patch 质量可继续优化：多候选源加权融合、按纹理方向搜索、边界梯度对齐；当前只做最优单源平移。
3. 扩散填充性能：1600px 下 12–14 s（debug 构建实测），需要接入 stage 1 的重任务调度与缓存，并在 release 下复测。
4. 前端验收：本阶段只做人工目视检查截图，**未进行真人盲评**，不得宣称达到商业级修复效果。
5. 大面积祛纹身/去胡渣（真实照片实测为模糊抹痕）在无模型前**不具备可交付质量**；目标矩阵保持 Partial，并在 UI 与报告中如实标注（见 §3.3）。
