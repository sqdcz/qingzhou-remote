#!/usr/bin/env bash
# 启停用于测试的独立虚拟显示（避免影响系统已有 X 服务）
set -uo pipefail
DISP="${DISP:-:99}"
PIDFILE="/tmp/xvfb99.pid"

start() {
  if [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null; then
    echo "Xvfb $DISP 已在运行 (pid $(cat "$PIDFILE"))"
    return
  fi
  Xvfb "$DISP" -screen 0 1600x900x24 -ac +extension GLX +render -noreset >/tmp/xvfb.log 2>&1 &
  echo $! > "$PIDFILE"
  sleep 2
  echo "Xvfb $DISP started (pid $(cat "$PIDFILE"))"
}

stop() {
  [ -f "$PIDFILE" ] && kill "$(cat "$PIDFILE")" 2>/dev/null && echo "stopped" && rm -f "$PIDFILE"
}

case "${1:-start}" in
  start) start ;;
  stop) stop ;;
  status) [ -f "$PIDFILE" ] && kill -0 "$(cat "$PIDFILE")" 2>/dev/null && echo running || echo stopped ;;
esac
