# S1.1 ONNX Runtime 统一与 Selfie 迁移报告

> 分支：`s1-perception-runtime`　任务书：`docs/S1_IMPLEMENTATION_TASK.md` §S1.1
> 日期：2026-12-04　状态：**实现完成，证据可复现**

## 1. 本阶段范围

S1.1 要求：

1. 统一 ONNX 推理运行时为 ONNX Runtime；CPU provider 必选、稳定默认，
   macOS CoreML EP 可选、运行时探测；
2. 校验模型输入/输出契约，provider 选择失败必须显式报错；
3. 记录 **provider 实际执行证据**（session、节点分配、耗时），不能只凭配置声明；
4. 原先走 tract 的 Selfie 皮肤分割改走同一 ORT 后端，删除重复加载/推理入口；
5. 补充 CPU/CoreML 输出一致性测试（容差比较，不要求逐位相同）。

本阶段**未**改动 Face / Pose / Selfie 解析的产品语义（那是 S1.3–S1.5），
只替换推理运行时并把 Selfie 的调用链切到 ORT。

## 2. 代码变更

| 文件 | 变更 |
|---|---|
| `src-tauri/Cargo.toml` / `Cargo.lock` | 新增 `ort = "=2.0.0-rc.15"`（`std` + `load-dynamic`；macOS 加 `coreml`），随包动态库，不要求用户安装 ORT/Python |
| `src-tauri/src/ai_engine/inference/onnx_proto.rs` | **新增** 零依赖 ONNX protobuf 只读解析器：`ir_version`/`opset`/`NodeProto` 数/输入输出形状；损坏文件返回 `E_MODEL_CORRUPT`，不 panic |
| `src-tauri/src/ai_engine/inference/ort_backend.rs` | **新增** 统一 `OrtBackend`：dylib 定位（环境变量 > 资源目录 > dev 目录）、`OnceLock` 进程级 `Environment`、CPU/CoreML provider、契约校验、超时硬终止（`RunOptions::terminate`）、可选 profiling、`runtime_info()` 证据 |
| `src-tauri/src/ai_engine/inference/backend.rs` | `PlanHandle` 增加 `Ort(Arc<Mutex<Session>>)`，旧 `Tract` 变体保留给尚未迁移的 YuNet |
| `src-tauri/src/ai_engine/inference/mod.rs` | 导出 `onnx_proto` / `ort_backend` |
| `src-tauri/src/ai_engine/skin_segmentation/onnx.rs` | Selfie 加载与推理 **从 `CpuTractBackend` 切到 `OrtBackend`**；失败仍写入 `LAST_FAILURE`，由状态层如实披露 |
| `src-tauri/src/lib.rs` | 启动时把资源目录注入 ORT dylib 搜索；预热线程不变（`onnx::load()` 内部已走 ORT） |
| `src-tauri/tauri.conf.json` | bundle resources 增加 `resources/models/onnxruntime/*`（dylib + LICENSE + ThirdPartyNotices） |
| `src-tauri/resources/models/onnxruntime/` | **新增** `libonnxruntime.1.32.0.dylib`（MAC-arm64，35,272,344 B，SHA256 `fa585fab…aae7`）、`LICENSE`、`ThirdPartyNotices.txt`，均来自 S0 审计的 ORT 1.32.0 |
| `src-tauri/tests/beauty_skin_model.rs` | 应用路径断言改为 `plan.backend == "onnxruntime-cpu"`；inspect 改用零依赖解析器 |
| `src-tauri/tests/s1_1_ort_selfie.rs` | **新增** 真实照片验收：16 张人像 × ORT CPU 推理、tract 对照、可选 CoreML 对照、profiling 节点证据、可视化 PNG、证据 JSON |
| `.gitignore` | 忽略 `test-artifacts/`（含真实照片派生图，隐私原因不入库，可由测试重建） |

## 3. 架构：为什么这样切

- **dylib 随包 + `load-dynamic`**：避免把 ORT 静态链进 90MB+ 的 Tauri 二进制，
  也避免「用户机器上有没有 ORT」成为运行时不确定性；首次 `load()` 才 dlopen，
  失败返回 `E_BACKEND` 并带搜索路径。
- **进程级 Environment 单例**：ORT 要求一个进程只创建一个 Environment；
  `OnceLock` 同时缓存失败原因，避免重复尝试刷日志。
- **CPU 默认、CoreML 显式**：Selfie CPU 稳态实测 23.5ms（目标 ≤250ms），
  没有理由为它默认启用带编译开销和数值差异的 CoreML。`LUMI_ORT_EP=coreml`
  严格启用、不可用即报错；`auto` 才在探测可用时优先 CoreML。选择结果写入
  `LoadedPlan.backend` 与 `runtime_info()`，不做静默 fallback。
- **契约守卫前移**：`onnx_proto` 在加载前校验 `[1,3,256,256]` → `[1,6,256,256]`，
  ORT session 建好后再校验实际输入名与输出形状，双重防止「换错权重仍能跑」。
- **超时硬终止**：`RunOptions::terminate()` 从计时线程调用，超时返回 `E_TIMEOUT`，
  不再依赖 tract 那种「跑完再检查」的软超时。

## 4. 真实照片证据（16 张，`test-assets/skin-v3/real/`）

复现：

```bash
cd src-tauri
cargo test --test s1_1_ort_selfie -- --nocapture
```

产物（已 gitignore，本地可查）：

- `test-artifacts/s1/ort-selfie-evidence.json`（机器可读，含每张照片明细）
- `test-artifacts/s1/ort-selfie-<照片名>.png`（原图 + 6 类 argmax 彩色蒙版并排）
- `test-artifacts/s1/ort-profile-cpu.json_*.json` / `ort-profile-coreml.json_*.json`（ORT 原始 profile）

### 4.1 汇总

| 指标 | 实测 | 目标 / 判定 |
|---|---|---|
| 模型 | `skin-parse-mediapipe-selfie-multiclass-256`，SHA256 `485774fe…587` | 与登记表一致 |
| provider（默认） | `onnxruntime-cpu`（`plan.backend` 实测） | CPU 必选 ✅ |
| 冷加载（debug 构建，含 SHA256+契约+session） | 中位 **667.8ms** | 一次性后台预热，不计入稳态目标 |
| 首次推理（warmup 后首张） | 19.5–27.9ms | — |
| 稳态中位 | **23.2ms** | ≤250ms ✅ |
| 稳态 P95 | **26.3ms** | — |
| ORT vs tract（同输入同权重） | max\|Δlogit\| **6.33e-05**，top-1 一致率 **100%**（16/16） | 数值等价 ✅ |
| ORT CPU vs CoreML（可选） | top-1 一致率最低 **98.70%**（16 张） | 容差内语义一致 ✅，仅记录 |
| 皮肤类占比 | 10.9%–95.9%（依照片构图） | 全部 >2%，模型确实在工作 ✅ |

逐张数据（完整表见 JSON）：

| 照片 | 尺寸 | 首次 ms | 稳态中位 ms | P95 ms | vs tract maxΔ | vs tract top1 | vs CoreML top1 |
|---|---|---|---|---|---|---|---|
| acne-oily-04-rosu.jpg | 2576×1932 | 27.9 | 23.5 | 24.5 | 1.73e-05 | 100.00% | 99.92% |
| acne-side-02-sedef94.jpg | 8160×6120 | 20.6 | 26.0 | 26.2 | 1.99e-05 | 100.00% | 99.91% |
| acne-side-03-sedef94.jpg | 4000×3000 | 20.2 | 22.8 | 29.5 | 2.26e-05 | 100.00% | 99.91% |
| glasses-elderly-16-rooster.jpg | 1920×2880 | 19.5 | 20.0 | 26.7 | 3.49e-05 | 100.00% | 99.64% |
| glasses-frontal-11-bangladesh.jpg | 3000×3000 | 24.0 | 28.3 | 30.6 | 2.88e-05 | 100.00% | 99.87% |
| hardlight-06-rice.jpg | 2000×3000 | 19.5 | 19.9 | 21.7 | 1.88e-05 | 100.00% | 99.94% |
| lowlight-profile-12-gnuckx.jpg | 1920×2889 | 19.6 | 24.0 | 26.3 | 4.63e-05 | 100.00% | 99.16% |
| normal-frontal-01-rainer.jpg | 4219×6329 | 24.2 | 25.4 | 26.1 | 1.62e-05 | 100.00% | 99.97% |
| normal-frontal-15-beer.jpg | 3000×3000 | 20.7 | 21.7 | 22.6 | 1.56e-05 | 100.00% | 99.97% |
| occlusion-hand-08-canadamike.jpg | 3600×4500 | 22.9 | 24.9 | 26.6 | 3.05e-05 | 100.00% | 99.74% |
| oily-sweat-07-asc.jpg | 3000×1984 | 20.6 | 25.8 | 27.5 | 1.55e-05 | 100.00% | 99.98% |
| oily-wet-05-laos.jpg | 4121×5837 | 20.6 | 20.4 | 27.4 | 1.44e-05 | 100.00% | 99.94% |
| pores-closeup-10-tongue.jpg | 6338×4851 | 22.8 | 20.2 | 24.5 | 6.33e-05 | 100.00% | 98.70% |
| rough-texture-09-cheroot.jpg | 5214×4000 | 21.7 | 20.5 | 22.5 | 2.75e-05 | 100.00% | 99.92% |
| skintone-african-13-williamstitt.jpg | 3000×2000 | 21.8 | 26.1 | 27.8 | 2.71e-05 | 100.00% | 99.93% |
| skintone-southasian-14-escriba.jpg | 3000×2000 | 19.6 | 20.4 | 25.4 | 1.23e-05 | 100.00% | 99.96% |

> 说明：以上是目前 **debug** 构建、测试进程内测量；S1.6 会在 release 构建下
> 用同一脚本复测并写入总报告（含 RSS 峰值）。debug 数值已低于目标 10 倍以上，
> 不担心 release 回归。

### 4.2 可视化产物

每张照片生成一张 512×256 PNG（左侧原图中心方裁，右侧 6 类 argmax 彩色蒙版：
背景灰 / 头发棕 / 身体肤色 / 面部肤色 / 衣服蓝 / 其他绿）。示例文件：

- `test-artifacts/s1/ort-selfie-normal-frontal-01-rainer.png`
- `test-artifacts/s1/ort-selfie-lowlight-profile-12-gnuckx.png`

## 5. Provider 实际执行证据

`runtime_info()`（测试中打印 / 写入 JSON）：

```text
ORT Build Info: git-branch=HEAD, git-commit-id=fab30a4, fp8-kv-cache=1, build type=Release
dylib=/Users/lu/Documents/lumi人像/src-tauri/resources/models/onnxruntime/libonnxruntime.1.32.0.dylib
coreml_ep_available=true
provider(默认)=onnxruntime-cpu
```

profiling（`OrtBackend::new_with_profiling` + `end_profiling`）对第一张真实照片
统计 `traceEvents` 中 `cat=="Node"` 的 `args.provider`：

| 运行 | Node 事件总数 | CPUExecutionProvider | CoreMLExecutionProvider |
|---|---|---|---|
| CPU EP | 174 | 174 | 0 |
| CoreML EP（`ALL` / NeuralNetwork） | 19 | 10 | **9** |

结论：CoreML EP 不只是「被配置」，而是真实接管了部分节点（9/19），其余节点因
不被 CoreML 支持回落到 CPU；这与 S0 的「CoreML 有真实执行」结论一致。默认生产
路径仍为 CPU，CoreML 仅在 `LUMI_ORT_EP=coreml/auto` 时使用，选择结果公开可查。

## 6. 契约与错误行为

- 输入：`[1,3,256,256]` F32 RGB，`ValueRange::MinusOneToOne`（与预处理
  `pixel/127.5 - 1` 严格一致，`TensorBatch` 校验量纲）。
- 输出：`[1,6,256,256]` F32 logits（NCHW，class 维在 axis=1），softmax 在
  `softmax_classes` 内做（ViT 内部的 Softmax 不是类别维）。
- 加载顺序：许可 → 文件存在 → 浅检查（体积/头）→ SHA256 → protobuf 契约 →
  ORT session 契约（输入名/输出形状）。
- 失败码：dylib 缺失 `E_BACKEND`；文件损坏 `E_MODEL_CORRUPT`；契约不符
  `E_MODEL_CONTRACT` / `E_MODEL_VERSION`；超时 `E_TIMEOUT`；推理失败 `E_INFER`。
  任何失败都会写入 `LAST_FAILURE`，`skin_segmentation::model::status()` 在 UI
  如实显示并回退几何蒙版——这是既有产品降级路径，不是「静默 fallback」。
- 损坏模型测试：`onnx_proto` 单测拒绝截断/垃圾文件；`beauty_skin_model` 的
  `failure_injection_never_panics_and_never_loads_untrusted_bytes` 继续通过。

## 7. 双引擎与旧实现处置

本阶段对 **Selfie** 已做到单引擎：

- `skin_segmentation/onnx.rs` 不再 import/调用 `CpuTractBackend`；
- `onnx::load()` / `load_from_spec()` / `run_segmentation()` 全部走 `OrtBackend`；
- 生产代码中 `CpuTractBackend::new()` 只剩 `ai/face.rs`（YuNet）与
  `commands/model_status.rs` 的 FaceDetect 状态字符串。

**tract 依赖尚未删除的原因（如实说明）**：Face（YuNet 5 点）仍走 tract，
按任务书它在 S1.3 被 MediaPipe Face 替换，届时 `tract-onnx`、`CpuTractBackend`、
`check_contract/inspect_contract` 与 `PlanHandle::Tract` 会在同一批次删除；
`model_status` 的 FaceDetect `backend:"cpu-tract"` 也会随 S1.3 一起改成 ORT/MediaPipe。
在 S1.3 提交前，tract 只服务尚未迁移的 Face，不存在 Selfie 双引擎。

## 8. 已知限制

1. CoreML 与 CPU 数值不等（max|Δ| 最高 0.55，top-1 仍 ≥98.7%）；CoreML 只作
   可选加速，不作为正确性基准；S1.6 报告会带逐模型数值验收表。
2. CoreML 首次 session 编译耗时数秒（S0 实测 12.6s），因此不放在启动预热路径；
   只有显式启用 CoreML 时才付这个成本。
3. debug 构建冷加载 677ms 主要花在 SHA256 + protobuf + session 创建；release
   会复测。加载失败不缓存 plan，权重修复后可重试。
4. `ONNX Runtime` 的 CoreML cache DB 在沙箱环境会打印
   `NetworkStorageDB` 之类 stderr 噪声（S0 已记录），不影响结果。

## 9. 验证命令

```bash
cd src-tauri
cargo check --lib
cargo test --lib ai_engine::inference::
cargo test --test beauty_skin_model
cargo test --test s1_1_ort_selfie -- --nocapture   # 需要 test-assets/ 与本机 dylib
```

结果（本次）：

- `cargo test --lib`：**742 passed / 0 failed / 3 ignored**
- `cargo test --test beauty_skin_model`：**8 passed**
- `cargo test --test s1_1_ort_selfie`：**2 passed**（16 张真实照片，耗时 122s）

## 10. 后续（不在本阶段）

- S1.2：Perception Worker 打包 + Rust client；
- S1.3：MediaPipe Face 478/blendshapes/4×4 矩阵接 `FaceProvider`，删除 YuNet/tract；
- S1.4：Pose Full 33+world+mask 替换 `DisabledPoseProvider`；
- S1.5：Selfie 6 类概率接 `MaskBuffer` 语义蒙版；
- S1.6：release 性能/RSS、许可证总审计、总报告与 PR。
