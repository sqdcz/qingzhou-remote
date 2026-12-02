#!/usr/bin/env bash
# 轻舟远程 · 原生客户端构建脚本
#
#   scripts/build.sh            # 编译 release
#   scripts/build.sh --debug    # 编得快，用于开发
#   scripts/build.sh --run      # 编译后直接启动
#
# 产物：client/native/target/release/qingzhou-native（Windows 上是 .exe）
# 说明：单文件，无运行时依赖。安装包见 docs/原生客户端.md 第四节。

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIR="$ROOT/client/native"
PROFILE="release"
RUN=0

while [[ $# -gt 0 ]]; do
  case "$1" in
    --debug) PROFILE="debug"; shift ;;
    --run) RUN=1; shift ;;
    -h|--help) sed -n '2,10p' "$0"; exit 0 ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
done

command -v cargo >/dev/null || { echo "缺少 cargo" >&2; exit 1; }

cd "$DIR"
if [[ "$PROFILE" == "release" ]]; then
  cargo build --release
else
  cargo build
fi

BIN="$DIR/target/$PROFILE/qingzhou-native"
[[ -f "$BIN" ]] || BIN="$BIN.exe"
[[ -f "$BIN" ]] || { echo "编译失败：找不到产物" >&2; exit 1; }

echo
echo "产物：$BIN"
echo "体积：$(du -h "$BIN" | cut -f1)"

if [[ $RUN -eq 1 ]]; then
  echo "启动…"
  exec "$BIN"
fi
