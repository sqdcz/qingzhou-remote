#!/usr/bin/env bash
# 在指定虚拟显示上启动一个 GUI 程序，等待若干秒后截图。
# 用法: launch-shot.sh <display> <out.png> <wait_sec> <cmd...>
set -uo pipefail
DISP="${1:?display}"; OUT="${2:?out}"; WAIT="${3:?wait}"; shift 3

export DISPLAY="$DISP"
export GDK_BACKEND=x11
export QT_QPA_PLATFORM=xcb
export WEBKIT_DISABLE_COMPOSITING_MODE=1
export LIBGL_ALWAYS_SOFTWARE=1

"$@" >/tmp/app_$(echo "$OUT" | tr '/.' '__').log 2>&1 &
APP_PID=$!
sleep "$WAIT"
if ! kill -0 "$APP_PID" 2>/dev/null; then
  echo "WARN: 进程已退出，日志尾部："
  tail -20 "/tmp/app_$(echo "$OUT" | tr '/.' '__').log"
fi
import -window root "$OUT" 2>/dev/null || xwd -root -silent | convert xwd:- "$OUT"
echo "screenshot -> $OUT"
