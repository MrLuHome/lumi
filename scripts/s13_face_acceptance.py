#!/usr/bin/env python3
"""S1.3 真实照片 Face Landmarker 验收。

对 test-assets 里的真实照片跑 MediaPipe Face Landmarker（478 点 3D + 52
blendshapes + 4×4 面部变换矩阵），产出：
  - 每图 `*_result.json`（真实推理原始输出）
  - 每图 `*_face478.png`（478 点叠加可视化 + 关键点编号抽查）
  - 每图 `*_thumb.jpg`（原图缩略图）
  - `summary.csv` / `summary.md`（检出情况 + 稳态耗时统计）

数据源是 `.venv` 里的 mediapipe 1.2.3（与随包 worker 同一模型/版本），保证点序与
官方拓扑一致。禁止 Mock：所有点、blendshapes、矩阵都来自真实推理。
"""
import json
import csv
import glob
import os
import statistics
import sys
import time

os.environ.setdefault("MPLCONFIGDIR", "/tmp/mplcache")

import numpy as np
import mediapipe as mp
from mediapipe.tasks import python as mp_python
from mediapipe.tasks.python import vision as mp_vision
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from PIL import Image

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MODEL = os.path.join(ROOT, "src-tauri", "resources", "models", "mediapipe", "face_landmarker.task")
OUT = os.path.join(ROOT, "test-artifacts", "s1.3")

# 关键点编号抽查（MediaPipe Face Landmarker 官方索引语义）
KEYPOINTS = {
    1: "nose_tip",
    33: "right_eye_outer",   # 图像左侧 = 被摄者右眼
    61: "mouth_right_corner",
    133: "right_eye_inner",
    291: "mouth_left_corner",
    468: "right_iris_center",
    473: "left_iris_center",
}

TOP_LEFT = 0  # 归一化 → 像素


def build_detector():
    opts = mp_vision.FaceLandmarkerOptions(
        base_options=mp_python.BaseOptions(model_asset_path=MODEL),
        output_face_blendshapes=True,
        output_facial_transformation_matrixes=True,
        num_faces=4,
        running_mode=mp_vision.RunningMode.IMAGE,
    )
    return mp_vision.FaceLandmarker.create_from_options(opts)


def to_pixels(norm_lm, w, h):
    return np.array([[lm.x * w, lm.y * h] for lm in norm_lm], dtype=np.float32)


def render_overlay(img_path, norm_landmarks, out_png, thumb_jpg):
    img = np.array(Image.open(img_path).convert("RGB"))
    h, w = img.shape[:2]
    fig, ax = plt.subplots(figsize=(w / 200, h / 200), dpi=200)
    ax.imshow(img)
    for face_lm in norm_landmarks:
        pts = to_pixels(face_lm, w, h)
        ax.scatter(pts[:, 0], pts[:, 1], s=1.2, c="#00e5ff", linewidths=0)
        for idx, name in KEYPOINTS.items():
            if idx < len(pts):
                x, y = pts[idx]
                ax.scatter([x], [y], s=22, c="#ff2d55", edgecolors="white", linewidths=0.4, zorder=5)
                ax.annotate(str(idx), (x, y), fontsize=5, color="#ff2d55", xytext=(2, 2),
                            textcoords="offset points")
    ax.set_axis_off()
    ax.set_xlim(0, w)
    ax.set_ylim(h, 0)
    fig.tight_layout(pad=0)
    fig.savefig(out_png, bbox_inches="tight", pad_inches=0)
    plt.close(fig)
    # 缩略图
    Image.open(img_path).convert("RGB").resize(
        (256, int(256 * h / w)) if w >= h else (int(256 * w / h), 256)
    ).save(thumb_jpg, quality=88)


def run_once(detector, path):
    """单次推理，返回 (faces, elapsed_ms)。"""
    img = mp.Image.create_from_file(path)
    t0 = time.perf_counter()
    result = detector.detect(img)
    elapsed = (time.perf_counter() - t0) * 1000.0
    return result, elapsed


def main():
    os.makedirs(OUT, exist_ok=True)
    detector = build_detector()

    photos = sorted(
        glob.glob(os.path.join(ROOT, "test-assets", "skin-v3", "real", "*.jpg"))
        + glob.glob(os.path.join(ROOT, "test-assets", "ai-suite", "*.jpg"))
    )
    if not photos:
        print("no test photos found", file=sys.stderr)
        return 1

    rows = []
    for path in photos:
        name = os.path.splitext(os.path.basename(path))[0]
        result, elapsed = run_once(detector, path)
        faces = result.face_landmarks or []
        blends = result.face_blendshapes or []
        mats = result.facial_transformation_matrixes or []
        img = Image.open(path).convert("RGB")
        w, h = img.size

        # per-face JSON
        face_payload = []
        for i, lm in enumerate(faces):
            bs = [
                {"name": c.category_name, "score": float(c.score)}
                for c in (blends[i] if i < len(blends) else [])
            ]
            # MediaPipe 返回 4×4 numpy；展平为 16 元素列主序，对齐 Rust protocol。
            mat4 = mats[i] if i < len(mats) else None
            mat_flat = mat4.flatten(order="F").tolist() if mat4 is not None else None
            pts = [[float(p.x), float(p.y), float(p.z)] for p in lm]
            xs = [p[0] for p in pts]
            ys = [p[1] for p in pts]
            bbox = {"x": min(xs), "y": min(ys), "width": max(xs) - min(xs), "height": max(ys) - min(ys)}
            face_payload.append({
                "face_id": f"face-{i}",
                "num_points": len(pts),
                "bbox_normalized": bbox,
                "blendshape_count": len(bs),
                "blendshapes": bs,
                "transformation_matrix_column_major": mat_flat,
                "matrix_valid": bool(mat_flat and len(mat_flat) == 16),
                "landmarks": pts,
            })

        with open(os.path.join(OUT, f"{name}_result.json"), "w") as f:
            json.dump({
                "photo": os.path.relpath(path, ROOT),
                "image_size": {"width": w, "height": h},
                "coordinate_space": "image-normalized-0..1",
                "topology_id": "mediapipe-face-478",
                "model_id": "face_landmarker.task",
                "model_version": "mediapipe-1.2.3",
                "runtime_provider": "mediapipe-python-venv",
                "elapsed_ms": elapsed,
                "num_faces": len(faces),
                "faces": face_payload,
            }, f, ensure_ascii=False)

        render_overlay(
            path,
            faces,
            os.path.join(OUT, f"{name}_face478.png"),
            os.path.join(OUT, f"{name}_thumb.jpg"),
        )

        rows.append({
            "photo": os.path.basename(path),
            "faces": len(faces),
            "status": "ok" if faces else "no_face",
            "points": face_payload[0]["num_points"] if faces else 0,
            "blendshapes": face_payload[0]["blendshape_count"] if faces else 0,
            "matrix_valid": "1" if (faces and face_payload[0]["matrix_valid"]) else "0",
            "elapsed_ms": round(elapsed, 2),
        })
        print(f"{name}: faces={len(faces)} pts={rows[-1]['points']} "
              f"bs={rows[-1]['blendshapes']} matrix={rows[-1]['matrix_valid']} "
              f"{elapsed:.1f}ms")

    # 稳态耗时：同图重复 20 次
    steady_photo = photos[0]
    run_once(detector, steady_photo)  # warm
    samples = [run_once(detector, steady_photo)[1] for _ in range(20)]
    med = statistics.median(samples)
    p95 = sorted(samples)[int(0.95 * len(samples)) - 1]
    steady = {"photo": os.path.basename(steady_photo), "n": len(samples),
              "median_ms": round(med, 2), "p95_ms": round(p95, 2),
              "min_ms": round(min(samples), 2), "max_ms": round(max(samples), 2)}

    # summary.csv
    with open(os.path.join(OUT, "summary.csv"), "w", newline="") as f:
        wr = csv.DictWriter(f, fieldnames=list(rows[0].keys()))
        wr.writeheader()
        wr.writerows(rows)

    # summary.md
    detected = sum(1 for r in rows if r["faces"] > 0)
    with open(os.path.join(OUT, "summary.md"), "w") as f:
        f.write("# S1.3 Face Landmarker 真实照片验收\n\n")
        f.write(f"- 数据源：`.venv` mediapipe 1.2.3（与随包 worker 同模型 `face_landmarker.task`）\n")
        f.write(f"- 图片总数：{len(rows)}；检出人脸的图：{detected}；显式 no_face：{len(rows)-detected}\n")
        f.write(f"- 坐标系：image-normalized-0..1（非像素）；topology=mediapipe-face-478\n")
        f.write(f"- 478 点 / 52 blendshapes / 4×4 列主序矩阵：见各 `*_result.json`\n\n")
        f.write("## 稳态耗时（同图重复 20 次）\n\n")
        f.write(f"- 图：`{steady['photo']}`；中位 {steady['median_ms']}ms；P95 {steady['p95_ms']}ms；"
                f"min {steady['min_ms']}ms；max {steady['max_ms']}ms\n")
        f.write(f"- 目标：Face 稳态中位 ≤30ms\n\n")
        f.write("## 每图检出\n\n")
        f.write("| 图 | 人脸 | 状态 | 点数 | blendshapes | 矩阵有效 | 耗时ms |\n")
        f.write("|---|---|---|---|---|---|---|\n")
        for r in rows:
            f.write(f"| {r['photo']} | {r['faces']} | {r['status']} | {r['points']} | "
                    f"{r['blendshapes']} | {r['matrix_valid']} | {r['elapsed_ms']} |\n")

    print(f"\nsteady-state median={med:.2f}ms p95={p95:.2f}ms (target <=30ms)")
    print(f"outputs -> {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
