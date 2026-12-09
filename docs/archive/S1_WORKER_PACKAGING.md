# S1.2 Perception Worker 打包与运行时设计（MediaPipe Native Runtime）

> 里程碑：S1 感知运行时（`s1-perception-runtime`）· 对应 `docs/S1_IMPLEMENTATION_TASK.md` §S1.2
> 代码：`src-tauri/src/ai_engine/perception_worker/`（Rust 客户端）+ `perception_worker/`（Python worker）
> 构建：`scripts/build_perception_worker.sh` → `src-tauri/resources/perception_worker/`（不入版本库）
> 验收测试：`src-tauri/tests/s1_2_worker.rs` · 证据：`test-artifacts/s1/perception-worker-evidence.json`、`test-artifacts/s1/worker-clean-env-evidence.json`
> 许可清单：`docs/S1_LICENSE_AND_MODEL_MANIFEST.md` §2.6 · 构建产物内 `licenses/THIRD_PARTY_NOTICES.md`

## 0. 结论速览

| 项 | 结论 |
|----|------|
| 运行时选择 | **随应用打包的隔离 CPython 3.11.15 + MediaPipe Python 1.2.3 Tasks API**（PyInstaller onedir sidecar），非开发机 Python、非用户手动 pip、非网络下载 |
| 产物 | `src-tauri/resources/perception_worker/`：`perception_worker` 可执行 + `_internal/`（Python/MediaPipe/numpy…）+ `licenses/` + `BUILD_INFO.json`；**147 MB**（144.1 MiB，`du` 对 227 MB 逻辑字节数） |
| 冷启动 | 干净环境（`env -i`、cwd=/tmp）单进程 ready **158–237 ms**；2 进程池含 warmup 约 **1.7 s**（应用后台启动，不阻塞窗口） |
| 稳态 | Face（478 点 + 52 blendshape + 16 矩阵）**14–20 ms**；Pose Full（33 + world 33 + mask）**59–66 ms**（Apple Silicon，2 worker，真实照片） |
| 离线 | 推理期间 **0 条网络审计记录**；模型随包；照片只经本地临时 raw 文件，JSON 不含像素/base64 |
| 并发 | 进程池 + `request_id` 隔离；2×3 并发与单线程基线 `max|Δ| = 0` |
| 故障 | 超时 30 s、崩溃自愈重建、坏图返回显式 `E_WORKER_REQUEST` 且不杀进程；**无任何静默 fallback** |
| 许可 | 随包汇总 8 项许可文本（MediaPipe Apache-2.0 LICENSE+NOTICE、numpy BSD-3、protobuf BSD-3、PyYAML MIT、certifi MPL-2.0、charset-normalizer MIT、CPython PSF-2.0、PyInstaller bootloader GPL-2.0 WITH Exception）；`s1_license_audit.py --strict` 阻断 0 |

## 1. 运行时选型评估（任务书要求「优先评估随应用打包的隔离 Python Runtime」）

三条可行路线在 S0/S1 实测后的对照：

| 路线 | 打包 | 许可 | 启动时延 | 维护成本 | 结论 |
|------|------|------|----------|----------|------|
| **A. 隔离 CPython + 官方 MediaPipe wheel（采用）** | PyInstaller onedir，147 MB，自包含 | Apache-2.0 + PSF/BSD/MIT/MPL；PyInstaller bootloader 有分发例外 | ready 158–237 ms（进程内模型加载）；池 1.7 s | 中：升级 mediapipe 需重打并重扫许可；无 C++ 构建链 | **采用**：官方 Tasks 行为最贴近上游，最快形成可验收链路 |
| B. Rust 直接绑定 MediaPipe C++（`libmediapipe`/Tasks C API） | 需自建 C++ 工具链、ABI 绑定或 cxx bridge | Apache-2.0 | 预计更低（无 Python 解释器） | 高：MediaPipe C++ 无稳定 ABI，Tasks C API 需自写 FFI/图构建；升级易碎 | 未采用：S1 周期内维护风险高，收益需再测 |
| C. 纯 Rust（tract/ORT 直接跑 `.task` 内含图） | 无解释器 | 各家许可 | 低 | 极高：`.task` 是 MediaPipe 图包，非裸 ONNX；需重实现 BlazeFace/FaceMesh/BlazePose 图与后处理（S0 已证 tract 不兼容 Pose `.task`） | 未采用：等价于重写官方管线 |

**决策记录（为什么 A 而非 B/C）**：S0 已验证官方 MediaPipe Python Tasks 在真实照片上给出 478/52/16 与 33/world/mask 的完整输出，且与官方模型卡一致；B 需要重写图执行与后处理，等于把「接入官方运行时」变成「自研运行时」；C 已实测不可行（`.task` 非 ONNX，tract 无法加载 Pose 图）。A 的代价是 147 MB 与一个 Python 进程，用**进程隔离**换取崩溃隔离，用**PyInstaller 冻结**换取「不依赖用户 Python」。

**没有采用「其他语言/运行时」**，故本条不触发「必须说明打包/许可/启动/维护成本」的替代论证；B/C 的对照与理由保留上表。

## 2. 架构

```
┌────────────────────── 应用进程（Tauri / Rust） ──────────────────────┐
│ commands::perception（capability / self_test）                        │
│        │                                                             │
│ ai_engine::perception_worker                                         │
│   PerceptionWorkerPool ── N × WorkerProcess（子进程）                 │
│        │  JSONL over stdin/stdout（协议 v1，1 行 1 消息，≤1 MiB）      │
│        │  raw RGBA 临时文件（不 base64）                              │
│        ▼                                                             │
│   resources/perception_worker/perception_worker（PyInstaller 冻结）   │
│     CPython 3.11.15 + mediapipe 1.2.3 Tasks                          │
│     FaceLandmarker（478/52/16）· PoseLandmarker Full（33/world/mask） │
│     模型：resources/models/mediapipe/*.task（随包，SHA 锁定）          │
└──────────────────────────────────────────────────────────────────────┘
```

设计要点：

- **单线程 worker + 进程池**：Python 侧不做线程共享，MediaPipe Tasks 对象只在所属进程内使用；并发由 Rust 池调度，天然避免 GIL/图重入问题。
- **进程隔离**：worker 崩溃/超时只影响当前请求；池在下次 acquire 时就地重建该 slot。启动失败（模型缺失/SHA 不符）直接让整池启动失败并在命令层返回 `failed`，**不降级到旧引擎**。
- **warmup**：`hello` 里的 `warmup=true` 让 worker 在 ready 前跑一次 1×1 空图，把 MediaPipe 图初始化摊到启动阶段；冷启动与稳态耗时分别记录（`cold_start_ms` vs 每次 `elapsed_ms`）。
- **后台启动**：`lib.rs::setup` 只起后台线程，窗口不等 worker；前端轮询 `perception_capability.state`。

## 3. IPC 协议 v1

实现：`perception_worker/protocol.py`（Python 无依赖）与 `src-tauri/src/ai_engine/perception_worker/protocol.rs` 双端对齐，`PROTOCOL_VERSION = 1`，`WORKER_NAME = lumi-perception-worker`。1 行 1 个 JSON；stderr 仅日志；启动失败在退出前回一条 `type=error`。

| 消息 | 方向 | 关键字段 |
|------|------|----------|
| `hello` | Rust → worker | `protocol`, `model_dir`（绝对路径）, `max_workers`, `warmup` |
| `ready` | worker → Rust | `worker_pid`, `mediapipe_version`, `cold_start_ms`, `models{face_landmarker,pose_landmarker_full}`（id/version/sha256）, `capabilities` |
| `request` | Rust → worker | `request_id`, `task`（`face_landmarker`/`pose_landmarker`/`self_test`）, `image_path`（raw 文件绝对路径）, `image_width/height`, `pixel_format`（`rgba8`/`rgb8`）, `options` |
| `response` | worker → Rust | `request_id` 回显, `task`, `status`（`ok`/`no_detection`/`unsupported`/`error`）, `elapsed_ms`, `model`, `coordinate_space=image_pixels_normalized`, `image_size`, `results`, 可选 `error{code,message}` |
| `shutdown` / `bye` | 双向 | 请求优雅退出；也可直接关 stdin/杀进程 |

图像与坐标约定（任务书 S1.2.4）：

- **像素不进 JSON**：Rust `PreparedImage` 用 `image_engine::buffer::fit_within(..., 2048)` 缩放 + `to_rgba8` 落成 `.rgba` 临时文件；worker 读文件后自行解码。临时目录 `lumi-perception-{pid}/`，Drop 清理；mask 由 worker 写自己的临时目录，Rust 读取后删除。
- **EXIF/方向**：应用解码层（`image_engine::buffer`）已按 EXIF 方向转正后再进 `PreparedImage`；协议只传「已转正的像素 + 宽高」，坐标全部归一化到该宽高，`NormalizedBbox::to_pixels` / `PoseLandmarkResult::normalized_to_source` 负责逆变换回**原始图像**尺寸（`source_width/source_height`）。
- **通道顺序**：`rgba8` 主格式（alpha 忽略），`rgb8` 仅诊断用；worker 校验文件长度 = 宽×高×bpp。
- **分辨率**：长边 ≤2048（`DEFAULT_MAX_EDGE`），对应 MediaPipe 输入侧的正常缩放；归一化坐标不随缩放置换。
- **mask 格式**：`f32le`，行优先，尺寸 = 结果图上标注的 `mask_width/height`；值域公开为 **0..1 概率**（worker 侧已转 `nan→0`、`clip(0,1)`，修复了 MPP `numpy_view()` 非拥有视图导致的 NaN 风险）。
- **错误码**：`E_WORKER_STARTUP/HANDSHAKE/PROTOCOL/TIMEOUT/EXITED/UNSUPPORTED/REQUEST/POOL_BUSY/IMAGE`、`E_MASK_MISSING/FORMAT/SIZE/READ/VALUE`；`WorkerError{fatal}` 决定池是否重建。

## 4. 打包与构建

```bash
# 前置：upstream/.venv 已有 mediapipe==1.2.3、PyInstaller==6.16.0、numpy；模型已落盘且 SHA 匹配
./scripts/build_perception_worker.sh            # 增量构建 + 写 BUILD_INFO + 汇总 licenses + 自检
./scripts/build_perception_worker.sh --clean    # 清缓存重建（约 3 分钟）
./scripts/build_perception_worker.sh --verify   # 只校验现有产物（含许可汇总）
```

关键实现（`scripts/build_perception_worker.sh`）：

- 构建前校验两个 `.task` 的 SHA256（`64184e22…` / `5134a3aa…`），与许可清单一致；
- `PYINSTALLER_CONFIG_DIR` 强制落在仓库内 `build/.pyinstaller-cache`（默认在 `~/Library/Application Support`，沙箱/CI 会拒绝写入——这是首次构建失败的真实原因）；
- `--onedir`（非 onefile）：冷启动更快、可增量更新，也是 macOS 公证更友好的形态；
- `--collect-all mediapipe` + `--exclude-module cv2/matplotlib/sounddevice`：只带 Tasks 真正用到的模块；产物实际 147 MB（其中 `mediapipe` 111 MB、`libpython3.11.dylib` 16 MB、numpy 6.4 MB）；
- 构建后 `write_build_info` 生成 `BUILD_INFO.json`（`lumi.perception_worker.build_info/1`：worker/protocol 版本、git commit、mediapipe/pyinstaller/python/platform、模型 id/version/sha256/size/license），`--version` 从此文件回显；
- `collect_licenses` 汇总随包许可到 `licenses/` 并生成 `THIRD_PARTY_NOTICES.md`（8 项；MediaPipe 的 Apache-2.0 LICENSE + 2.5 MB NOTICE 一并随包）；
- `verify` 检查 `--version` 的 protocol/frozen/模型 SHA、`licenses/` 必需文件、体积与可执行 SHA；任何一项失败退出非 0。

`tauri.conf.json` 资源声明：

```json
"resources/models/mediapipe/*",
"resources/perception_worker/*"
```

> 注意：Tauri v2 的 `bundle.resources` glob 不接受「匹配 0 文件」的模式（首次 `resources/perception_worker/**` 因产物尚未生成被 build script 拒绝：`glob pattern ... path not found or didn't match any files`）。单星号匹配目录后 Tauri 会递归复制，故用 `perception_worker/*`。

## 5. 启动与稳态性能（真实照片）

硬件：Apple Silicon macOS 27.2.1 arm64；测量入口为冻结产物，非开发 Python。

| 场景 | 数值 | 来源 |
|------|------|------|
| 单进程 ready（干净环境 `env -i`，warmup 开启） | cold_start_ms=157.96，ready 用时 196 ms | `test-artifacts/s1/worker-clean-env-evidence.json` |
| 单进程 ready（重复运行） | 237.4 ms / 158–237 ms | 同文件历史运行 |
| 2 进程池启动（含 warmup，锁步启动） | 1678 ms | `test-artifacts/s1/perception-worker-evidence.json` |
| Face 478+52+矩阵（真实人像） | 14.3 / 15.3 / 19.0 / 19.7 ms（4 张） | 两份证据 |
| Face no_detection（无脸图） | 6.2 ms | 同 |
| Pose Full 33+world+mask（全身） | 58.8 / 60.5 / 66.3 ms | 同 |
| 并发 2 worker × 3 请求 vs 单线程 | `max|Δ| = 0`（结果完全一致） | 验收测试输出 |
| mask 体积 | 958×1275×f32 = 4,885,800 B | clean-env 证据 |

结论：Face/Pose 单次推理均远低于 UI 交互阈值；冷启动在后台完成，用户首次触发感知时通常已 ready 1.7 s 以上。

## 6. 离线与隐私

- 模型 `.task` 随包（`resources/models/mediapipe/`），worker 启动只读本地文件；照片只写本地临时 `.rgba`，**不上传、不 base64、不出进程边界**。
- 网络审计：worker 内 `socket` 级审计钩子（`LUMI_WORKER_NETWORK_AUDIT=1`）在验收中记录到 **0 条网络调用**；证据见两份 evidence JSON 的 `offline.network_audit_count`。
- **上游 telemetry 披露（必须保留）**：MediaPipe Tasks 按官方隐私声明会上报性能/使用 metrics 到 Google（不含输入照片/视频），官方未给关闭开关；本 worker 的审计证明 S1.2 实际调用路径未触发网络，但**不能推断 telemetry 永久不触发**。产品发布前需隐私政策披露与用户告知，见 `docs/S1_LICENSE_AND_MODEL_MANIFEST.md` §5。审计钩子也是回归保险：若未来 telemetry 被触发，S1.2 验收测试的审计断言会失败。
- 崩溃/超时：请求 30 s 超时（`DEFAULT_REQUEST_TIMEOUT`）、启动 120 s（`DEFAULT_STARTUP_TIMEOUT`）；超时或 EOF 抛 `E_WORKER_TIMEOUT`/`E_WORKER_EXITED`（fatal），池下次 acquire 重建进程；当前请求返回明确错误，绝不伪造输出。

## 7. 「干净 macOS 环境」验证（任务书 S1.2.6）

已完成的验证：把冻结产物与模型作为**仅有的两个输入**，在 `env -i` 清空环境变量、cwd=/tmp 下运行（harness 只用系统 `/usr/bin/python3` 的标准库驱动 stdin/stdout）：

```bash
env -i HOME=/tmp/lumi-clean-env PATH=/usr/bin:/bin \
  src-tauri/resources/perception_worker/perception_worker
# hello → ready(cold_start_ms=157.96) → face(478/52/16) → pose(33/world/mask) → shutdown，exit 0
```

证据：`test-artifacts/s1/worker-clean-env-evidence.json`（含可执行 SHA256、两个模型 SHA256、环境清单、网络审计 0 条、mask 字节数）。

**未完成/限制**（不得声称已做）：

1. 未换一台全新 macOS 机器/干净用户账号验证（当前为同一开发机、清空环境变量）；
2. 未做「物理断网」验证（以进程级网络审计 + 模型随包 + 无网络代码路径作为证据）；
3. 当前产物为 **arm64 only**，x86_64/Windows/Linux 未构建、未验证；
4. 未做代码签名/公证（沿用现有 ad-hoc 签名状态，S1.6 发布门禁处理）。

这些限制已登记为 S1.6 收尾项；在验收报告中会按「已实测/未实测」原样列出。

## 8. 故障处理与测试覆盖

| 场景 | 行为 | 覆盖 |
|------|------|------|
| 模型缺失/SHA 不符 | worker 启动返回 error 并 exit 2；池启动失败，命令层 `failed` | `scripts/build_perception_worker.sh` 构建前校验 + 池启动测试 |
| worker 崩溃/EOF | 当前请求 `E_WORKER_EXITED`；下次 acquire 重建进程 | `process.rs` 单测 + 池重建逻辑 |
| 请求超时 | `E_WORKER_TIMEOUT`（fatal），杀进程；池重建 | `process.rs` 超时单测 |
| 坏图（文件被删/尺寸不符） | `E_WORKER_REQUEST`（非 fatal），**进程继续可用** | `s1_2_worker.rs` 实测 |
| 迟到响应/乱序 | `wait_for_response` 按 request_id 丢弃迟到旧响应 | `process.rs` 单测 |
| 并发隔离 | 2 worker × 3 请求结果与单线程基线完全一致 | `s1_2_worker.rs` 实测 |
| 无 detections | `status=no_detection` 显式返回空结果，不伪造 | face/person 实测 |

Rust 客户端单测（`cargo test --lib`, 模块内）+ 冻结产物验收测试（`cargo test --test s1_2_worker`）分工：单测覆盖协议序列化、`PreparedImage` 缩放/清理、进程握手/超时/迟到响应；验收测试只打真实冻结产物与真实照片，并写 `test-artifacts/s1/perception-worker-evidence.json`。

## 9. 维护成本与升级注意

- **升级 mediapipe 版本**：改 `upstream/.venv` 依赖 → 重跑 `build_perception_worker.sh --clean` → 重跑 `s1_2_worker` 与 `s1_license_audit.py --strict` → 更新 `docs/S1_LICENSE_AND_MODEL_MANIFEST.md` §2.6 与 `licenses/`；模型 `.task` 的 id/version/SHA 同时写死在构建脚本与 `BUILD_INFO.json`。
- **体积**：147 MB sidecar 对桌面安装包可接受，但每增一个媒体依赖都会显著增重；任何新依赖必须先查 `_internal` 实际收集结果，再更新许可清单。
- **Python 运行时安全更新**：python-build-standalone 版本升级按「构建脚本 + 许可清单 + 干净环境证据」三件套重做；CPython 静态链接的 OpenSSL/libffi 等第三方声明以发行版 LICENSE 为准（见 `licenses/THIRD_PARTY_NOTICES.md`）。
- **不要 onefile**：onefile 每次启动解压 147 MB，冷启动不可接受；升级时保留 onedir。
- **不要静默 fallback**：S1.3/S1.4 的 Provider 在池 `failed` 时必须显式报错；这是 S1 的硬约束（旧 YuNet/tract 链在同批删除）。

## 10. 文件与证据索引

| 文件 | 说明 |
|------|------|
| `src-tauri/src/ai_engine/perception_worker/{mod,error,protocol,process,pool}.rs` | Rust 客户端：配置/图像准备/协议/进程/池 |
| `perception_worker/{main,worker,protocol,runtime,imaging}.py` | Python worker：握手、请求循环、MediaPipe 封装、图像解码 |
| `scripts/build_perception_worker.sh` | 构建 + BUILD_INFO + 许可汇总 + 自检 |
| `src-tauri/tests/s1_2_worker.rs` | 冻结产物验收（真实照片/并发/坏图/离线/证据 JSON） |
| `test-artifacts/s1/perception-worker-evidence.json` | 2 worker 池验收证据（含耗时/体积/许可检查） |
| `test-artifacts/s1/worker-clean-env-evidence.json` | 干净环境离线证据 |
| `docs/S1_LICENSE_AND_MODEL_MANIFEST.md` §2.6 | sidecar 依赖逐项许可与随包许可文本登记 |

> 构建产物（`src-tauri/resources/perception_worker/`、`build/.pyinstaller-cache/`、`build/perception_worker/`）已在 `.gitignore` 忽略；任何 release 构建都必须先跑构建脚本并验证 SHA，不接受「仓库里捡到一份旧产物」。
