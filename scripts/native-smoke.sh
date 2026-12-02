#!/usr/bin/env bash
# 原生客户端冒烟测试：
#   1. 起虚拟显示（没有 DISPLAY 时）
#   2. 启动程序，等窗口出现
#   3. 依次点开六个页面、进一次会话，逐页截图
#   4. 检查进程存活（有没有 panic）
#
# 产物：docs/screens/smoke/*.png
# 这不是单元测试，断言只覆盖"能起来、能点、不崩"，观感靠人眼看截图。

set -uo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="$ROOT/client/native/target/release/qingzhou-native"
OUT="$ROOT/docs/screens/smoke"
DISP="${SMOKE_DISPLAY:-:120}"
OWN_XVFB=0
FAIL=0

cleanup() {
  pkill -x qingzhou-native 2>/dev/null || true
  if [[ $OWN_XVFB -eq 1 && -n "${XVFB_PID:-}" ]]; then kill "$XVFB_PID" 2>/dev/null || true; fi
}
trap cleanup EXIT

[[ -x "$BIN" ]] || { echo "找不到 $BIN，先跑 scripts/build.sh" >&2; exit 1; }
mkdir -p "$OUT"

if ! xdpyinfo -display "$DISP" >/dev/null 2>&1; then
  echo "== 启动虚拟显示 $DISP =="
  Xvfb "$DISP" -screen 0 1280x800x24 >/tmp/xvfb-smoke.log 2>&1 &
  XVFB_PID=$!
  OWN_XVFB=1
  sleep 2
  command -v openbox >/dev/null && { DISPLAY="$DISP" openbox >/tmp/openbox-smoke.log 2>&1 & sleep 1; }
fi

export DISPLAY="$DISP"
export LIBGL_ALWAYS_SOFTWARE=1

echo "== 启动程序 =="
"$BIN" >/tmp/native-smoke.log 2>&1 &
APP_PID=$!
sleep 4

# 按 pid 找窗口：xdotool 对 UTF-8 窗口标题匹配不可靠
WID=$(xdotool search --pid "$APP_PID" --onlyvisible 2>/dev/null | tail -1)
if [[ -z "$WID" ]]; then
  echo "  FAIL 窗口没有出现，日志："
  cat /tmp/native-smoke.log
  exit 1
fi
echo "  OK   窗口出现 id=$WID"

xdotool windowmove "$WID" 0 0
xdotool windowsize "$WID" 1000 660
sleep 1

cap() {
  sleep 1.0
  import -window root "/tmp/smoke-$1.png" 2>/dev/null
  python3 -c "from PIL import Image; Image.open('/tmp/smoke-$1.png').crop((0,0,1000,660)).save('$OUT/$1.png')"
}

echo "== 逐页截图 =="
cap 01-home
xdotool mousemove 100 154 click 1; cap 02-recent
xdotool mousemove 100 190 click 1; cap 03-devices
xdotool mousemove 100 526 click 1; cap 04-transfer
xdotool mousemove 100 561 click 1; cap 05-usage
xdotool mousemove 100 602 click 1; cap 06-settings

# 深色
xdotool mousemove 864 18 click 1; sleep 0.8
xdotool mousemove 100 118 click 1; cap 07-home-dark

# 进一次会话：设备 → cubebox → 输密码 → 连接
xdotool mousemove 100 190 click 1; sleep 0.8
xdotool mousemove 500 368 click 1; sleep 0.9
cap 08-dialog
xdotool mousemove 500 314 click 1; sleep 0.3
xdotool type --delay 45 "smoke123"; sleep 0.4
xdotool mousemove 610 396 click 1; sleep 1.2
cap 09-session

if pgrep -x qingzhou-native >/dev/null; then
  echo "  OK   进程存活，无 panic"
else
  echo "  FAIL 进程已退出"
  tail -20 /tmp/native-smoke.log
  FAIL=1
fi

echo
echo "截图已存到 docs/screens/smoke/（$(ls "$OUT" | wc -l) 张）"
echo "注意：断言只保证能起来、能点、不崩；界面观感请人工看截图。"
exit $FAIL
