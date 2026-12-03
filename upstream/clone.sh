#!/bin/bash
set -x
# 网络受限环境请自行 export HTTPS_PROXY=...（本机 S0 审计时使用本地代理 7890）
cd "$(dirname "$0")/src"
for r in pixpark/gpupixel google-ai-edge/mediapipe ZhengPeng7/BiRefNet drliuhuan/bilateral-skin-smoothing; do
  name=$(basename "$r")
  [ -d "$name" ] && { echo "exists $name"; continue; }
  timeout 900 git clone --depth 1 "https://github.com/$r.git" "$name" || echo "CLONE_FAIL $r"
done
for d in */; do echo "== $d"; git -C "$d" log -1 --format='%H %ad %s' --date=iso 2>/dev/null; done
