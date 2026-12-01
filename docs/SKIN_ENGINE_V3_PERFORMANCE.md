# Skin Engine V3.0 性能与内存报告

> 数据来源：`src-tauri/tests/skin_v3_perf.rs`（可复跑，任务书阶段 5）。
> 除非特别标注，本文数字均为 **release 构建实测**（`cargo test --release`），
> 机器：macOS / Apple Silicon / 16GB RAM。debug 数字仅用于相对比较与回归。
> 本文不含任何估算当实测的表述：估算值只出现在「内存口径公式」与优化建议里，且明确标注。

## 1. 测试环境与口径

- 构建：`cargo test --release`（优化开启）。
- 计时：`std::time::Instant` 包住 `render_with_report` / `run_skin_retouch`；
  每个分辨率只跑一次，含首次懒加载（模型读取）与分配器抖动，绝对误差约 ±10%。
- 素材：`src-tauri/tests/fixtures/v2_preview/` 的 1600px 真实照片；
  3200/4243 由同一张图 `resize` 放大（模拟导出分辨率）。
- 高分辨率：`test-assets/skin-v3/real/acne-side-02-sedef94.jpg`（8160×6120，49.9MP，
  Wikimedia Commons，许可见 [IMAGE_SOURCES](SKIN_ENGINE_V3_IMAGE_SOURCES.md)），
  用 `fit_within` 缩到 24.7MP（5739×4304）与 38.9MP（7200×5400）。
- 内存：峰值 RSS 用 `/usr/bin/time -l` 测**整个测试进程**；引擎缓冲用
  `bytes ≈ 66 × ROI 像素` 的保守公式估算（不含全图副本、PNG 编解码与分配器开销）。

## 2. 全链路耗时（release）

| 分辨率 | 像素 | detect(ms) | render(ms) | meanΔRGB |
|---|---|---|---|---|
| 1600×1067 | 1.7MP | 62 | 16 | 0.0118 |
| 3200×2134 | 6.8MP | 81 | 63 | 0.0086 |
| 4243×2830 | 12.0MP | 107 | 108 | 0.0084 |

detect = `FaceEngine` 初始化 + YuNet 检测（产品内引擎复用，此值为一次性冷启动成本）；
render = `render_with_report`（蒙版构建 + 磨皮 + 合成全图）。
→ **release 下 12MP 全链 ~215ms**，前端拖动滑杆场景（1600px 预览）~80ms 量级可接受。

## 3. 磨皮引擎耗时分解（release）

| 分辨率 | ROI(px) | 蒙版构建(ms) | 磨皮引擎(ms) | 引擎 at 1px | keep1 | recovered(px) |
|---|---|---|---|---|---|---|
| 1600×1067 | 133×224 = 29,792 | 217 | 13 | 0.44 µs/px | 0.713 | 525 |
| 3200×2134 | 265×449 = 118,985 | 61 | 52 | 0.44 µs/px | 0.740 | 1345 |
| 4243×2830 | 352×595 = 209,440 | 72 | 97 | 0.46 µs/px | 0.746 | 838 |
| 5739×4304 (24.7MP) | 1413×2041 = 2,883,933 | 487 | 1552 | **0.54 µs/px** | 0.670 | 0 |
| 7200×5400 (38.9MP) | 1773×2563 = 4,544,199 | 451 | 2416 | **0.53 µs/px** | 0.668 | 0 |

（`蒙版构建` = 6 类分割推理 + 蒙版融合；`磨皮引擎` = `run_skin_retouch`：
频率分离 + 双边网格 + 自适应 + 质量门 + 融合。1600px 首次蒙版构建含模型冷启动 217ms，
后续同分辨率 ~60–70ms。）

结论：

1. 磨皮引擎随 ROI 像素近似线性：**≈0.44–0.54 µs/像素（release）**，
   高分辨率略慢（缓存未命中增加），不是超线性。
2. 小分辨率（≤12MP）时**蒙版构建占大头**；高分辨率时引擎成本与蒙版成本同量级，
   24MP 约 2.0s、40MP 约 2.9s（蒙版 + 引擎合计），可接受但不轻。
3. 24/40MP 的 `recovered=0`：质量门没有触发局部恢复（大 ROI 下模型更「平滑」，
   纹理损失比在 0.25–0.55 区间外），与 12MP 的 838px 不同——见 §5 一致性风险。
4. debug vs release：引擎约 **15×**（debug 12MP 1442ms vs release 97ms），
   分割推理约 **30×**（2241ms vs 72ms）。release 是唯一应引用的性能口径。

## 4. 内存

- 引擎新增缓冲（按 ROI 像素估算，保守口径 **≈66 B/ROI像素**）：
  `orig_rgb 12B + rgb 12B + luma 4B + alpha 4B + protect 4B + process_w 4B + atten 4B + recovery 4B ≈ 48B`
  再加频率分离 padded planes（`pad=(radius*2+4).min(40)`）与引导滤波临时的 ~18B。
  → 1600px ROI：**2MB**；3200px：**7MB**；12MP：**13MB**；
  24.7MP：**182MB**；38.9MP：**286MB**（单脸）。
- **实测峰值 RSS：3,476,652,032 B ≈ 3.24GB**（`/usr/bin/time -l` 跑 24MP+40MP 测试进程）。
  组成：50MP JPEG 解码后的 RGBA16 全图 400MB + 缩放副本 + 每个分辨率各一份
  `image.clone()` 输出 + 蒙版/引擎缓冲 + 测试进程本身。**这是上限式测量**（同进程连跑两次、
  保留 50MP 原图），真实应用单图导出预计显著低于此值，但 16GB 机器上做 40MP 导出
  仍应避免同时保留多份全图副本。
- 产品层既有成本（不计入本引擎）：全图 `Image16` RGBA16（12MP 96MB / 40MP 320MB）、
  PNG 编码缓冲、撤销快照。

## 5. 已知一致性与风险（如实记录，未解决）

1. **自适应/质量门的绝对阈值按 1600px 口径标定**（`adaptive.rs` 的
   `texture_low=0.008/texture_high=0.045`、`quality_gate.rs` 的 `min_texture=0.010`、
   `report.rs` 的 risk 标定常数 0.86/0.42）。高分辨率 ROI 更大、皮肤细节更细，
   同一阈值会偏严/偏松。**实测证据**：public keep1 随分辨率
   0.713→0.740→0.746（1600→12MP）但在 24.7/38.9MP 跌到 0.670/0.668，
   说明高分辨率下相对处理量变了。**当前未做分辨率归一化。**
2. **预览/导出分辨率一致性**：预览 1600（`PREVIEW_MAX_EDGE=1800` 内）与导出
   3200/12MP 的 keep 差 0.013–0.033（可接受但非一致）；24/40MP 掉到 0.67 属于
   1 的具体表现。真正一致需要把滤波尺度/阈值按「相对脸宽」归一化，本阶段未做。
3. **取消及时性（已验证）**：release 12MP 完整运行 85ms；在第 20ms 取消后
   **26ms 返回 `Cancelled`**（比完整运行早 69%），不继续占用 CPU/内存。
   测试 `cancel_mid_engine_returns_early` 可复跑。长时间压测未做。
4. **多脸 40MP 内存叠加**：当前逐脸串行处理，但每脸 Mask/ROI 缓冲在同一次 render 内
   依次分配释放；理论峰值 ≈ 单脸级。未在真实多人 40MP 素材上实测（素材只覆盖单人）。
5. **24/40MP recovered=0**：质量门在高分辨率下不触发（阈值问题，见 1），
   需按 ROI 归一化后复核。

## 6. 优化建议（未实施，属后续工作）

1. **蒙版缓存到 pipeline 层**：相邻参数调整（只改强度/三档）时分割结果不变，
   现有 `perception::cache` 已能命中解析层，但 `pipeline` 每次 render 仍重建 `SkinMask`；
   把缓存键扩到 pipeline 可省 60–490ms/帧。
2. **引擎缓冲复用**：rgb/planes/luma/atten/recovery 按 ROI 尺寸做池化，减少高分辨率分配抖动。
3. **阈值分辨率归一化**：`texture_low/high`、`min_texture`、risk 常数改为按
   `ROI 宽度/脸宽` 缩放，或统一在归一化分辨率上判定后再映射回像素。
4. 多脸并行或 ROI 批处理（当前串行；40MP 多脸是内存峰值来源）。
5. 在 CI 上用 release 跑 `perf_engine_stage_breakdown` 建基线，防性能回退。

## 7. 复跑命令

```bash
cd src-tauri

# debug（快速回归，看相对变化）
cargo test --test skin_v3_perf -- --nocapture --test-threads=1

# release（本文口径：1600/3200/12MP 全链 + 引擎分解 + 取消）
cargo test --release --test skin_v3_perf -- --nocapture --test-threads=1

# 24MP / 40MP 实测（解码 50MP 素材，内存峰值约 3.2GB，单独跑）
cargo test --release --test skin_v3_perf -- --ignored --nocapture --test-threads=1

# 峰值 RSS（对上一条的测试进程）
BIN=$(ls -t target/release/deps/skin_v3_perf-* | grep -v '\.d$' | head -1)
/usr/bin/time -l "$BIN" perf_high_resolution --ignored --nocapture --test-threads=1
```

> 24/40MP 测试依赖 `test-assets/skin-v3/real/`（gitignore）；素材缺失会自动跳过。
