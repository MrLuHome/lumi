#!/usr/bin/env bash
# 构建 S1.2 的 MediaPipe perception worker 打包产物（PyInstaller onedir）。
#
# 产物：`src-tauri/resources/perception_worker/`（不入版本库，由本脚本生成）
#   ├── perception_worker         # 自包含可执行文件
#   ├── BUILD_INFO.json           # 版本/模型 SHA/构建时间（--version 回显）
#   ├── licenses/                 # 随包第三方许可全文 + THIRD_PARTY_NOTICES.md
#   └── _internal/                # PyInstaller 运行时（Python + MediaPipe）
#
# 设计约束（对应 docs/S1_IMPLEMENTATION_TASK.md S1.2）：
# - 离线：只打包本地 `pip` 已安装的 mediapipe 与本地 .task 模型，不联网下载；
# - 可复现：模型 SHA256 写死校验，构建参数固定；
# - 可自检：构建后运行 `--version` 校验 frozen/protocol/模型身份。
#
# 用法：
#   scripts/build_perception_worker.sh            # 增量构建
#   scripts/build_perception_worker.sh --clean    # 清空 PyInstaller 缓存后重建
#   scripts/build_perception_worker.sh --verify   # 只校验现有产物
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PYTHON="${LUMI_PYTHON:-$ROOT/upstream/.venv/bin/python}"
MODEL_DIR="$ROOT/src-tauri/resources/models/mediapipe"
OUT_DIR="$ROOT/src-tauri/resources/perception_worker"
CACHE_DIR="$ROOT/build/.pyinstaller-cache"
DIST_DIR="$ROOT/src-tauri/resources"
SPEC_DIR="$ROOT/build/perception_worker"
WORK_DIR="$ROOT/build/perception_worker/work"
PYI_NAME="perception_worker"

FACE_MODEL="face_landmarker.task"
FACE_SHA="64184e229b263107bc2b804c6625db1341ff2bb731874b0bcc2fe6544e0bc9ff"
POSE_MODEL="pose_landmarker_full.task"
POSE_SHA="5134a3aad27a58b93da0088d431f366da362b44e3ccfbe3462b3827a839011b1"

clean=0
verify_only=0
for arg in "$@"; do
  case "$arg" in
    --clean) clean=1 ;;
    --verify) verify_only=1 ;;
    -h|--help)
      sed -n '2,22p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *) echo "未知参数：$arg" >&2; exit 2 ;;
  esac
done

log() { printf '[build-perception-worker] %s\n' "$*"; }
die() { printf '[build-perception-worker] 错误：%s\n' "$*" >&2; exit 1; }

sha256_of() {
  if command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    "$PYTHON" -c 'import hashlib,sys;print(hashlib.sha256(open(sys.argv[1],"rb").read()).hexdigest())' "$1"
  fi
}

# ---- 前置检查 --------------------------------------------------------------
[ -x "$PYTHON" ] || die "找不到 Python：${PYTHON}（先创建 upstream/.venv 并安装 mediapipe/pyinstaller）"
[ -f "$MODEL_DIR/$FACE_MODEL" ] || die "缺少模型：$MODEL_DIR/$FACE_MODEL"
[ -f "$MODEL_DIR/$POSE_MODEL" ] || die "缺少模型：$MODEL_DIR/$POSE_MODEL"
face_sha="$(sha256_of "$MODEL_DIR/$FACE_MODEL")"
pose_sha="$(sha256_of "$MODEL_DIR/$POSE_MODEL")"
[ "$face_sha" = "$FACE_SHA" ] || die "face 模型 SHA 不符：$face_sha != $FACE_SHA"
[ "$pose_sha" = "$POSE_SHA" ] || die "pose 模型 SHA 不符：$pose_sha != $POSE_SHA"
"$PYTHON" -c 'import PyInstaller' 2>/dev/null || die "PyInstaller 未安装：$PYTHON -m pip install pyinstaller==6.16.0"
[ -f "$ROOT/perception_worker/main.py" ] || die "缺少 perception_worker/main.py"

BUILD_INFO="$DIST_DIR/$PYI_NAME/BUILD_INFO.json"
EXE="$DIST_DIR/$PYI_NAME/$PYI_NAME"

write_build_info() {
  "$PYTHON" - "$BUILD_INFO" "$ROOT" "$MODEL_DIR" "$FACE_MODEL" "$FACE_SHA" "$POSE_MODEL" "$POSE_SHA" <<'PY'
import datetime
import json
import os
import platform
import subprocess
import sys

out, root, model_dir, face_model, face_sha, pose_model, pose_sha = sys.argv[1:8]
sys.path.insert(0, root)
import mediapipe  # noqa: E402
import PyInstaller as pyinstaller  # noqa: E402
import perception_worker  # noqa: E402
from perception_worker.protocol import PROTOCOL_VERSION  # noqa: E402

try:
    commit = subprocess.check_output(
        ["git", "-C", root, "rev-parse", "HEAD"], text=True
    ).strip()
except Exception:
    commit = None

def model_record(name: str, sha: str) -> dict:
    path = os.path.join(model_dir, name)
    return {
        "file": name,
        "id": {
            "face_landmarker.task": "mediapipe-face-landmarker",
            "pose_landmarker_full.task": "mediapipe-pose-landmarker-full",
        }[name],
        "version": "float16/1",
        "sha256": sha,
        "size_bytes": os.path.getsize(path),
        "license": "Apache-2.0",
    }

payload = {
    "schema": "lumi.perception_worker.build_info/1",
    "worker": perception_worker.WORKER_NAME,
    "worker_version": perception_worker.__version__,
    "protocol": PROTOCOL_VERSION,
    "built_at": datetime.datetime.now(datetime.timezone.utc).isoformat(),
    "git_commit": commit,
    "mediapipe_version": mediapipe.__version__,
    "pyinstaller_version": pyinstaller.__version__,
    "python_version": platform.python_version(),
    "platform": platform.platform(),
    "frozen": True,
    "packaging": "pyinstaller-onedir",
    "models": [model_record(face_model, face_sha), model_record(pose_model, pose_sha)],
}
with open(out, "w", encoding="utf-8") as handle:
    json.dump(payload, handle, indent=2, ensure_ascii=False)
    handle.write("\n")
print("[build-perception-worker] 写入 BUILD_INFO.json：", out)
PY
}

# 随包许可文本：PyInstaller 产物只收集运行时真用到的模块，许可证文本需要
# 单独汇总（Apache-2.0 的 LICENSE/NOTICE 必须随包分发；PSF/BSD/MIT/MPL 同理）。
collect_licenses() {
  "$PYTHON" - "$OUT_DIR" "$PYTHON" <<'PYLIC'
import glob
import os
import shutil
import sys

out_dir, python = sys.argv[1:3]
internal = os.path.join(out_dir, "_internal")
lic_dir = os.path.join(out_dir, "licenses")
if os.path.isdir(lic_dir):
    shutil.rmtree(lic_dir)
os.makedirs(lic_dir)

import site as _site  # noqa: E402

site_packages = _site.getsitepackages()[0]

def one(pattern: str) -> str:
    matches = sorted(glob.glob(pattern))
    if not matches:
        raise SystemExit(f"许可收集失败：找不到 {pattern}")
    return matches[-1]

def copy_tree(src: str, dest: str) -> list[str]:
    os.makedirs(dest, exist_ok=True)
    copied = []
    for entry in sorted(os.listdir(src)):
        source = os.path.join(src, entry)
        target = os.path.join(dest, entry)
        if os.path.isdir(source):
            copied += copy_tree(source, target)
        else:
            shutil.copyfile(source, target)
            copied.append(target)
    return copied

records: list[tuple[str, str, str, str]] = []
def record(package: str, version: str, spdx: str, where: str) -> None:
    records.append((package, version, spdx, where))

# 1) 已随 _internal 打包的 wheel（PEP 639 把许可放在 dist-info/licenses/）
for package, spdx in [
    ("mediapipe", "Apache-2.0"),
    ("numpy", "BSD-3-Clause"),
]:
    dist_info = one(os.path.join(internal, f"{package}-*.dist-info"))
    version = os.path.basename(dist_info)[len(package) + 1 : -len(".dist-info")]
    licenses = os.path.join(dist_info, "licenses")
    if not os.path.isdir(licenses):
        licenses = dist_info
    dest = os.path.join(lic_dir, package)
    copied = [p for p in copy_tree(licenses, dest) if os.path.basename(p) != "METADATA"]
    if not copied:
        raise SystemExit(f"许可收集失败：{dist_info} 内没有许可文件")
    record(package, version, spdx, os.path.relpath(dest, out_dir))

# 2) 已被 PyInstaller 编入产物的 venv 包（按 _internal 顶层模块名映射）
for package, module, spdx in [
    ("protobuf", "google", "BSD-3-Clause"),
    ("pyyaml", "yaml", "MIT"),
    ("certifi", "certifi", "MPL-2.0"),
    ("charset_normalizer", "charset_normalizer", "MIT"),
]:
    if not os.path.isdir(os.path.join(internal, module)):
        continue
    dist_info = one(os.path.join(site_packages, f"{package.replace('-', '_')}-*.dist-info"))
    version = os.path.basename(dist_info).rsplit(".dist-info")[0].split("-", 1)[1]
    candidates = [
        os.path.join(dist_info, "licenses"),
        os.path.join(dist_info, "LICENSE"),
        os.path.join(dist_info, "LICENSE.txt"),
    ]
    sources = [c for c in candidates if os.path.exists(c)]
    if not sources:
        continue
    dest = os.path.join(lic_dir, package)
    if os.path.isfile(sources[0]):
        os.makedirs(dest, exist_ok=True)
        shutil.copyfile(sources[0], os.path.join(dest, "LICENSE"))
    else:
        copy_tree(sources[0], dest)
    record(package, version, spdx, os.path.relpath(dest, out_dir))

# 3) CPython 运行时（PSF-2.0）+ PyInstaller bootloader（GPL-2.0-or-later WITH Exception）
stdlib_license = os.path.join(
    os.path.dirname(os.path.dirname(os.path.realpath(python))),
    "lib",
    f"python{'.'.join(str(v) for v in sys.version_info[:2])}",
    "LICENSE.txt",
)
if not os.path.isfile(stdlib_license):
    raise SystemExit(f"许可收集失败：找不到 CPython 许可文本 {stdlib_license}")
dest = os.path.join(lic_dir, "python")
os.makedirs(dest, exist_ok=True)
shutil.copyfile(stdlib_license, os.path.join(dest, "LICENSE.txt"))
record("CPython", f"{sys.version_info.major}.{sys.version_info.minor}.{sys.version_info.micro}", "PSF-2.0", "licenses/python")

pyi_dist_info = one(os.path.join(site_packages, "pyinstaller-*.dist-info"))
pyi_version = os.path.basename(pyi_dist_info).rsplit(".dist-info")[0].split("-", 1)[1]
pyi_copying = one(os.path.join(pyi_dist_info, "licenses", "COPYING.txt"))
dest = os.path.join(lic_dir, "pyinstaller")
os.makedirs(dest, exist_ok=True)
shutil.copyfile(pyi_copying, os.path.join(dest, "COPYING.txt"))
record("PyInstaller", pyi_version, "GPL-2.0-or-later WITH Bootloader-exception", "licenses/pyinstaller")

lines = [
    "# Perception Worker 随包第三方许可",
    "",
    "本目录由 `scripts/build_perception_worker.sh` 在构建/校验时自动生成。",
    "",
    "| 包 | 版本 | 许可证 | 许可文本位置 |",
    "| --- | --- | --- | --- |",
]
for package, version, spdx, where in records:
    lines.append(f"| {package} | {version} | {spdx} | `{where}` |")
lines += [
    "",
    "说明：",
    "",
    "- MediaPipe wheel 内含 `licenses/LICENSE`（Apache-2.0）与 `licenses/NOTICE`（含其第三方组件声明），两者均已复制到 `licenses/mediapipe/`，满足 Apache-2.0 再分发义务。",
    "- CPython 由 python-build-standalone 构建，静态链接 OpenSSL/libffi/zlib/sqlite 等组件；其完整第三方声明随该发行版提供，本产物复制 PSF 许可全文，逐库声明以 python-build-standalone 发行版 `LICENSE` 为准。",
    "- PyInstaller 仅作为打包工具使用；bootloader 以 GPL-2.0-or-later WITH Bootloader Exception 嵌入，`licenses/pyinstaller/COPYING.txt` 为官方许可全文。",
    "- `_internal/*.dist-info/licenses/` 仍保留原始副本，本目录是给分发与审计用的汇总视图。",
    "",
]
with open(os.path.join(lic_dir, "THIRD_PARTY_NOTICES.md"), "w", encoding="utf-8") as handle:
    handle.write("\n".join(lines))
print(f"[build-perception-worker] 许可文本已汇总：{len(records)} 项 → {lic_dir}")
PYLIC
}

verify() {
  collect_licenses
  [ -x "$EXE" ] || die "找不到产物可执行文件：$EXE"
  [ -f "$BUILD_INFO" ] || die "缺少 BUILD_INFO.json：$BUILD_INFO"
  [ -s "$OUT_DIR/licenses/THIRD_PARTY_NOTICES.md" ] || die "缺少 licenses/THIRD_PARTY_NOTICES.md"
  [ -s "$OUT_DIR/licenses/mediapipe/NOTICE" ] || die "缺少 licenses/mediapipe/NOTICE（Apache-2.0 义务）"
  [ -s "$OUT_DIR/licenses/python/LICENSE.txt" ] || die "缺少 licenses/python/LICENSE.txt"
  local version_json
  version_json="$("$EXE" --version 2>/dev/null)" || die "产物 --version 执行失败"
  "$PYTHON" - "$version_json" "$FACE_SHA" "$POSE_SHA" <<'PY'
import json
import sys

raw, face_sha, pose_sha = sys.argv[1:4]
data = json.loads(raw)
assert data["worker"] == "lumi-perception-worker", data
assert data["protocol"] == 1, data
assert data["frozen"] is True, data
build = data.get("build") or {}
models = {m["file"]: m for m in build.get("models", [])}
assert models["face_landmarker.task"]["sha256"] == face_sha, models
assert models["pose_landmarker_full.task"]["sha256"] == pose_sha, models
print(
    "[build-perception-worker] 自检通过：version=%s protocol=%s mediapipe=%s frozen=%s"
    % (data["version"], data["protocol"], data.get("build", {}).get("mediapipe_version"), data["frozen"])
)
PY
  local size
  size="$(du -sh "$DIST_DIR/$PYI_NAME" | cut -f1)"
  log "产物体积：${size}（$DIST_DIR/${PYI_NAME}）"
  log "可执行文件 SHA256：$(sha256_of "$EXE")"
}

if [ "$verify_only" = "1" ]; then
  verify
  exit 0
fi

# ---- 构建 ------------------------------------------------------------------
if [ "$clean" = "1" ]; then
  log "清理缓存与旧产物"
  rm -rf "$CACHE_DIR" "$SPEC_DIR" "$OUT_DIR"
fi
mkdir -p "$CACHE_DIR" "$SPEC_DIR" "$WORK_DIR"

log "使用 Python：$PYTHON"
log "PyInstaller：$("$PYTHON" -c 'import PyInstaller as p; print(p.__version__)')"
log "MediaPipe：$("$PYTHON" -c 'import mediapipe; print(mediapipe.__version__)')"

# PYINSTALLER_CONFIG_DIR 必须落在 workspace 内：默认缓存目录在沙箱外会
# 被拒绝（PermissionError: Operation not permitted）。
PYINSTALLER_CONFIG_DIR="$CACHE_DIR" "$PYTHON" -m PyInstaller \
  --noconfirm \
  --clean \
  --onedir \
  --name "$PYI_NAME" \
  --distpath "$DIST_DIR" \
  --workpath "$WORK_DIR" \
  --specpath "$SPEC_DIR" \
  --paths "$ROOT" \
  --collect-all mediapipe \
  --exclude-module cv2 \
  --exclude-module matplotlib \
  --exclude-module sounddevice \
  "$ROOT/perception_worker/main.py"

write_build_info
verify

log "完成。tauri.conf.json 的 resources 需包含 resources/perception_worker/*（licenses 一并随包）"
