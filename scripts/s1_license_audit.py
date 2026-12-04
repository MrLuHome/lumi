#!/usr/bin/env python3
"""S1 感知运行时 · 模型资产与第三方许可离线审计。

用途
----
1. 扫描 `src-tauri/resources/models/**` 与 `src-tauri/resources/perception_worker/**`；
2. 计算每个资产/依赖文件的 SHA-256 与大小，与机器可读清单
   `docs/assets/s1_license/s1_license_manifest.json` 对账；
3. 检测「随包权重没有登记」「登记了但文件缺失」「SHA/大小不匹配」
   「随包模型缺少 LICENSE/NOTICE」四类缺失；
4. 输出 `docs/assets/s1_license/models.csv`（逐项状态），供发布前人工与法务复核。

约束
----
- **完全离线**：不访问网络、不下载模型；清单中的 URL 仅作为证据记录。
- **只读**：除 `--csv` 指定的输出文件外不写任何文件。
- 不改动 `src-tauri/resources/perception_worker/` 与 Rust/前端源码。

用法
----
    python3 scripts/s1_license_audit.py                 # 人类可读摘要 + 写 CSV
    python3 scripts/s1_license_audit.py --strict        # 有阻断项时退出码 1（CI/发布闸门）
    python3 scripts/s1_license_audit.py --quiet         # 只输出结论行
    python3 scripts/s1_license_audit.py --csv /tmp/models.csv --models-dir /tmp/models

退出码
------
    0  扫描完成（默认；--strict 时仅当无阻断项）
    1  --strict 且存在阻断项
    2  清单文件/参数错误

状态含义
--------
    OK                        文件存在且大小/SHA 与清单一致
    SHA_MISMATCH              实际 SHA-256 与清单不一致（阻断）
    SIZE_MISMATCH             实际大小与清单不一致（阻断）
    MISSING_REQUIRED          清单要求随包但文件不存在（阻断）
    LICENSE_FILE_MISSING      随包权重的许可文件缺失（阻断）
    PENDING_BUILD             目录型产物尚未构建（如 sidecar 未产出；警告）
    WORKER_NOT_BUILT          perception_worker/ 不存在（警告）
    PRESENT_NOT_EXPECTED      记录为「不随包/S1 删除基线」却仍在随包目录（警告/阻断）
    UNREGISTERED_ASSET        随包目录出现未登记权重（阻断）
    UNREGISTERED_WORKER_FILE  sidecar 内出现未登记二进制/大文件（警告，需人工判定）
    PACKAGED_NOT_IN_MANIFEST  检测到已打包依赖但清单无记录（阻断）
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import os
import re
import sys
from datetime import datetime, timezone

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_MANIFEST = os.path.join(ROOT, "docs", "assets", "s1_license", "s1_license_manifest.json")
DEFAULT_CSV = os.path.join(ROOT, "docs", "assets", "s1_license", "models.csv")
DEFAULT_MODELS_DIR = os.path.join(ROOT, "src-tauri", "resources", "models")
DEFAULT_WORKER_DIR = os.path.join(ROOT, "src-tauri", "resources", "perception_worker")

WEIGHT_EXTS = {
    ".onnx", ".task", ".tflite", ".dylib", ".so", ".binarypb", ".pb",
    ".engine", ".mlmodel", ".pt", ".pth", ".safetensors", ".bin", ".onnx.data",
}
WORKER_BINARY_EXTS = {".so", ".dylib", ".a", ".pyz", ".pyd", ".dll", ".node"}
LICENSE_NAME_RE = re.compile(
    r"(LICENSE|COPYING|NOTICE|THIRD_PARTY|3RD_PARTY|CONVERSION|SOURCE|AUTHORS|MODIFICATIONS|RELINK|README)",
    re.IGNORECASE,
)

CSV_FIELDS = [
    "id", "category", "name", "packaged", "required", "path_or_scope",
    "exists", "size_bytes", "size_expected", "sha256", "sha256_expected",
    "version", "runtime", "license_code", "license_weights", "training_data",
    "redistribution", "commercial", "legal_status", "status", "evidence",
]


def sha256_of(path: str) -> str:
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        while True:
            chunk = fh.read(1024 * 1024)
            if not chunk:
                break
            h.update(chunk)
    return h.hexdigest()


def now_iso() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def fmt_size(n) -> str:
    if n is None:
        return ""
    try:
        n = int(n)
    except (TypeError, ValueError):
        return str(n)
    for unit in ("B", "KiB", "MiB", "GiB"):
        if abs(n) < 1024.0 or unit == "GiB":
            return f"{n} B" if unit == "B" else f"{n:.1f} {unit}"
        n /= 1024.0
    return str(n)


class Audit:
    def __init__(self, manifest: dict, models_dir: str, worker_dir: str):
        self.manifest = manifest
        self.models_dir = models_dir
        self.worker_dir = worker_dir
        self.rows: list[dict] = []
        self.blockers: list[str] = []
        self.warnings: list[str] = []
        self.notes: list[str] = []
        self.scanned_models_files: list[str] = []
        self.scanned_worker_files: list[str] = []
        self.worker_present = os.path.isdir(worker_dir)

    # ---------- util ----------
    def _add(self, row: dict, status: str) -> None:
        row["status"] = status
        self.rows.append(row)

    def _block(self, msg: str) -> None:
        self.blockers.append(msg)

    def _warn(self, msg: str) -> None:
        self.warnings.append(msg)

    def _base_row(self, asset: dict) -> dict:
        return {
            "id": asset.get("id", ""),
            "category": asset.get("category", ""),
            "name": asset.get("name", ""),
            "packaged": str(bool(asset.get("packaged", False))).lower(),
            "required": str(bool(asset.get("required", False))).lower(),
            "path_or_scope": asset.get("path", ""),
            "exists": "false",
            "size_bytes": "",
            "size_expected": str(asset.get("size_bytes", "") if asset.get("size_bytes") else ""),
            "sha256": "",
            "sha256_expected": asset.get("sha256", ""),
            "version": asset.get("version", ""),
            "runtime": asset.get("runtime", ""),
            "license_code": asset.get("license_code", ""),
            "license_weights": asset.get("license_weights", ""),
            "training_data": asset.get("training_data", ""),
            "redistribution": asset.get("redistribution", ""),
            "commercial": asset.get("commercial", ""),
            "legal_status": asset.get("legal_status", ""),
            "evidence": "",
        }

    @staticmethod
    def _evidence_str(asset: dict) -> str:
        parts = []
        for ev in asset.get("evidence", []) or []:
            if ev.get("type") == "url":
                parts.append(f"{ev.get('url')} ({ev.get('captured', '')})")
            else:
                parts.append(f"{ev.get('path')} ({ev.get('captured', '')})")
        return " ; ".join(parts)

    # ---------- models ----------
    def check_asset(self, asset: dict) -> None:
        row = self._base_row(asset)
        row["evidence"] = self._evidence_str(asset)
        rel = asset.get("path", "")
        abspath = os.path.join(ROOT, rel) if rel and not os.path.isabs(rel) else rel

        # 目录型产物（sidecar），交给 worker 检查
        if asset.get("is_dir"):
            if os.path.isdir(abspath):
                row["exists"] = "true"
                n = sum(len(fs) for _, _, fs in os.walk(abspath))
                row["size_bytes"] = f"dir({n} files)"
                self._add(row, "OK")
            else:
                self._add(row, "PENDING_BUILD")
                if asset.get("recommended"):
                    self._warn(f"目录型产物尚未构建：{rel}")
            return

        # 构建产物/Cargo.lock 这类链接型条目：只校验存在性
        if asset.get("check") == "exists":
            if os.path.exists(abspath):
                row["exists"] = "true"
                self._add(row, "OK")
            else:
                self._add(row, "MISSING_REQUIRED")
                self._block(f"缺失（必需）：{rel} [{asset.get('id')}]")
            return

        packaged = bool(asset.get("packaged", False))
        exists = os.path.isfile(abspath)
        row["exists"] = str(exists).lower()

        if not exists:
            if packaged and asset.get("required", False):
                self._add(row, "MISSING_REQUIRED")
                self._block(f"清单要求随包但文件缺失：{rel} [{asset.get('id')}]")
            elif packaged:
                self._add(row, "MISSING_REQUIRED")
                self._warn(f"可选项未产出（不阻断）：{rel} [{asset.get('id')}]")
            else:
                self._add(row, "NOT_PRESENT")
            return

        size = os.path.getsize(abspath)
        row["size_bytes"] = str(size)
        if packaged:
            sha = sha256_of(abspath)
            row["sha256"] = sha
            exp_sha = (asset.get("sha256") or "").strip()
            exp_size = asset.get("size_bytes") or 0
            if exp_size and int(exp_size) != size:
                self._add(row, "SIZE_MISMATCH")
                self._block(
                    f"大小不匹配：{rel} 实际 {size} B，清单 {exp_size} B [{asset.get('id')}]"
                )
                return
            if exp_sha and sha.lower() != exp_sha.lower():
                self._add(row, "SHA_MISMATCH")
                self._block(
                    f"SHA-256 不匹配：{rel} 实际 {sha}，清单 {exp_sha} [{asset.get('id')}]"
                )
                return
            missing_lic = []
            for comp in asset.get("companion_licenses", []) or []:
                if not os.path.isfile(os.path.join(ROOT, comp)):
                    missing_lic.append(comp)
            if missing_lic:
                self._add(row, "LICENSE_FILE_MISSING")
                self._block(
                    f"随包模型缺少许可文件：{rel} 需要 {', '.join(missing_lic)} [{asset.get('id')}]"
                )
                return
            status = "OK"
            # 训练数据未核实的条目不算阻断，但必须持续提示
            if asset.get("legal_status") == "DISCLOSED_UNVERIFIED":
                self._warn(
                    f"{rel} 训练数据许可未披露（已在清单披露，发布说明中不得声称全链路已清）"
                )
            self._add(row, status)
            return

        # packaged=False：仅当它出现在随包目录时才提示
        in_packaging_dir = os.path.commonpath(
            [os.path.abspath(abspath), os.path.abspath(self.models_dir)]
        ) == os.path.abspath(self.models_dir)
        if in_packaging_dir and asset.get("removed_after_s1"):
            self._add(row, "PRESENT_REMOVAL_PENDING")
            self._warn(
                f"删除前基线仍在随包目录（S1 完成后应移除，且不得再被 tauri.conf.json 引用）：{rel}"
            )
        elif in_packaging_dir and asset.get("allow_local_presence"):
            self._add(row, "PRESENT_ALLOWED")
            self._warn(
                f"本地可选模型存在（不随包、不进入 tauri.conf.json）：{rel}"
            )
        elif in_packaging_dir:
            self._add(row, "PRESENT_NOT_EXPECTED")
            self._block(f"非随包资产出现在随包目录：{rel} [{asset.get('id')}]")
        else:
            self._add(row, "NOT_PRESENT")

    def scan_models_extra(self) -> None:
        """随包目录里出现清单之外的权重文件 -> 阻断。"""
        if not os.path.isdir(self.models_dir):
            self._warn(f"随包模型目录不存在：{os.path.relpath(self.models_dir, ROOT)}")
            return
        registered: set[str] = set()
        for asset in self.manifest.get("assets", []):
            p = asset.get("path", "")
            if p:
                registered.add(os.path.normpath(os.path.join(ROOT, p)))
            for comp in asset.get("companion_licenses", []) or []:
                registered.add(os.path.normpath(os.path.join(ROOT, comp)))
        for dirpath, dirnames, filenames in os.walk(self.models_dir):
            dirnames[:] = sorted(d for d in dirnames if d not in {".git", "__pycache__"})
            for fname in sorted(filenames):
                if fname == ".DS_Store":
                    continue
                full = os.path.normpath(os.path.join(dirpath, fname))
                rel = os.path.relpath(full, ROOT)
                self.scanned_models_files.append(rel)
                if full in registered:
                    continue
                ext = os.path.splitext(fname)[1].lower()
                if ext in WEIGHT_EXTS:
                    self._block(f"随包目录存在未登记权重文件：{rel}")
                elif LICENSE_NAME_RE.search(fname):
                    continue  # 许可/说明类附件允许存在
                elif os.path.getsize(full) > 1024 * 1024:
                    self._warn(f"随包目录存在未登记大文件（需人工判定）：{rel}")

    # ---------- worker ----------
    def scan_worker(self) -> None:
        deps = self.manifest.get("worker", {}).get("dependencies", []) or []
        for dep in deps:
            row = {
                "id": dep.get("id", ""),
                "category": "worker-dep",
                "name": dep.get("name", ""),
                "packaged": "unknown",
                "required": str(bool(dep.get("required_in_bundle"))).lower(),
                "path_or_scope": dep.get("dir", "src-tauri/resources/perception_worker"),
                "exists": "false",
                "size_bytes": "",
                "size_expected": "",
                "sha256": "",
                "sha256_expected": "",
                "version": dep.get("version", ""),
                "runtime": "PyInstaller sidecar",
                "license_code": dep.get("spdx", ""),
                "license_weights": "",
                "training_data": dep.get("training_data", ""),
                "redistribution": dep.get("redistribution", ""),
                "commercial": dep.get("commercial", ""),
                "legal_status": "CLEARED" if dep.get("spdx") else "LEGAL_REVIEW_PENDING",
                "evidence": " ; ".join(dep.get("evidence", []) or []),
                "status": "",
            }
            if not self.worker_present:
                row["status"] = "WORKER_NOT_BUILT"
                self.rows.append(row)
                continue
            patterns = dep.get("detect_patterns", []) or []
            matched = []
            for full in self.scanned_worker_files:
                rel = os.path.relpath(full, self.worker_dir)
                if any(p in rel for p in patterns):
                    matched.append(rel)
            if matched:
                row["packaged"] = "true"
                row["exists"] = "true"
                row["size_bytes"] = f"{len(matched)} files"
                row["status"] = "OK"
                if not dep.get("spdx"):
                    row["status"] = "PACKAGED_NOT_IN_MANIFEST"
                    self._block(f"sidecar 依赖无许可证记录：{dep.get('name')}")
                spdx = (dep.get("spdx") or "").upper()
                if spdx in {"NOASSERTION", "UNVERIFIED", "UNKNOWN"}:
                    self._block(f"sidecar 依赖许可证未知：{dep.get('name')}")
            else:
                row["packaged"] = "false" if dep.get("required_in_bundle") else "not-detected"
                if dep.get("required_in_bundle"):
                    row["status"] = "PACKAGED_NOT_IN_MANIFEST"
                    self._warn(
                        f"清单声明随包但未在 sidecar 中检出：{dep.get('name')}（构建后需复核）"
                    )
                else:
                    row["status"] = "NOT_PRESENT"
            self.rows.append(row)

        if not self.worker_present:
            self._warn(
                "perception_worker/ 尚未构建：依赖清单待产物出现后重扫（"
                f"{os.path.relpath(self.worker_dir, ROOT)}）"
            )
            return

        # 未登记的二进制/大文件
        known = set()
        for dep in deps:
            for p in dep.get("detect_patterns", []) or []:
                known.add(p)
        unregistered = []
        for full in self.scanned_worker_files:
            rel = os.path.relpath(full, self.worker_dir)
            if LICENSE_NAME_RE.search(os.path.basename(rel)):
                continue
            if any(p in rel for p in known):
                continue
            ext = os.path.splitext(rel)[1].lower()
            if ext in WORKER_BINARY_EXTS:
                unregistered.append(rel)
        if unregistered:
            for rel in unregistered[:20]:
                self._warn(f"sidecar 未登记二进制（需人工判定许可）：{rel}")
            if len(unregistered) > 20:
                self._warn(f"...另有 {len(unregistered) - 20} 个未登记二进制，见 CSV/人工排查")

        # 许可文本是否随产物
        license_files = [
            rel for full in self.scanned_worker_files
            for rel in [os.path.relpath(full, self.worker_dir)]
            if LICENSE_NAME_RE.search(os.path.basename(rel))
        ]
        if not license_files:
            self._warn(
                "sidecar 产物内未检出许可文本（licenses/、NOTICE、THIRD_PARTY*）："
                "发布前需补入 Python/mediapipe/numpy/opencv 等许可汇总，否则不满足归档告知义务"
            )
        else:
            self.notes.append(f"sidecar 内检出 {len(license_files)} 个许可/说明文件（见 CSV 行 worker-license-bundle）")

    def collect_worker_files(self) -> None:
        if not self.worker_present:
            return
        for dirpath, dirnames, filenames in os.walk(self.worker_dir):
            dirnames[:] = sorted(d for d in dirnames if d not in {".git", "__pycache__"})
            for fname in sorted(filenames):
                if fname == ".DS_Store":
                    continue
                self.scanned_worker_files.append(os.path.join(dirpath, fname))

    # ---------- run ----------
    def run(self) -> None:
        for asset in self.manifest.get("assets", []):
            self.check_asset(asset)
        self.scan_models_extra()
        self.collect_worker_files()
        self.scan_worker()

    # ---------- output ----------
    def write_csv(self, path: str) -> None:
        os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
        with open(path, "w", newline="", encoding="utf-8") as fh:
            writer = csv.DictWriter(fh, fieldnames=CSV_FIELDS)
            writer.writeheader()
            for row in self.rows:
                writer.writerow({k: row.get(k, "") for k in CSV_FIELDS})

    def summary(self, manifest_path: str, csv_path: str) -> str:
        ok = sum(1 for r in self.rows if r["status"] == "OK")
        bad = [r for r in self.rows if r["status"] in {
            "SHA_MISMATCH", "SIZE_MISMATCH", "MISSING_REQUIRED",
            "LICENSE_FILE_MISSING", "UNREGISTERED_ASSET", "PACKAGED_NOT_IN_MANIFEST",
            "PRESENT_NOT_EXPECTED",
        }]
        lines = []
        lines.append("== S1 许可与模型资产审计 ==")
        lines.append(f"清单：{os.path.relpath(manifest_path, ROOT)}")
        lines.append(f"模型目录：{os.path.relpath(self.models_dir, ROOT)}"
                     f"（{len(self.scanned_models_files)} 个文件）")
        lines.append(
            f"sidecar：{os.path.relpath(self.worker_dir, ROOT)}"
            + (f"（{len(self.scanned_worker_files)} 个文件）" if self.worker_present else "（尚未构建）")
        )
        lines.append(f"条目：{len(self.rows)}  正常：{ok}  阻断：{len(self.blockers)}  警告：{len(self.warnings)}")
        if self.blockers:
            lines.append("-- 阻断项 --")
            lines.extend(f"  [BLOCK] {b}" for b in self.blockers)
        if self.warnings:
            lines.append("-- 警告项 --")
            lines.extend(f"  [WARN] {w}" for w in self.warnings)
        if self.notes:
            lines.extend(f"  [INFO] {n}" for n in self.notes)
        lines.append(f"CSV：{os.path.relpath(csv_path, ROOT)}")
        lines.append("说明：本脚本不联网；URL 为人工于清单 crawl_date 抓取的证据记录；自动检查不能替代法务审核。")
        return "\n".join(lines)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(
        description="S1 模型资产与第三方许可离线审计（配合 docs/assets/s1_license/s1_license_manifest.json）"
    )
    parser.add_argument("--manifest", default=DEFAULT_MANIFEST, help="机器可读清单 JSON")
    parser.add_argument("--csv", default=DEFAULT_CSV, help="输出 CSV 路径")
    parser.add_argument("--models-dir", default=DEFAULT_MODELS_DIR, help="随包模型目录")
    parser.add_argument("--worker-dir", default=DEFAULT_WORKER_DIR, help="perception_worker 目录")
    parser.add_argument("--strict", action="store_true", help="存在阻断项时退出码 1")
    parser.add_argument("--quiet", action="store_true", help="只输出最后一行结论")
    args = parser.parse_args(argv)

    if not os.path.isfile(args.manifest):
        print(f"[FATAL] 清单不存在：{args.manifest}", file=sys.stderr)
        return 2
    try:
        with open(args.manifest, encoding="utf-8") as fh:
            manifest = json.load(fh)
    except json.JSONDecodeError as exc:
        print(f"[FATAL] 清单 JSON 解析失败：{exc}", file=sys.stderr)
        return 2

    audit = Audit(manifest, args.models_dir, args.worker_dir)
    audit.run()
    audit.write_csv(args.csv)
    text = audit.summary(args.manifest, args.csv)
    print(text)
    if args.quiet:
        print(
            f"RESULT blockers={len(audit.blockers)} warnings={len(audit.warnings)} "
            f"entries={len(audit.rows)} csv={os.path.relpath(args.csv, ROOT)}"
        )
    if audit.blockers and args.strict:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
