#!/usr/bin/env bash
# 本机启停 hbbs / hbbr，供可行性验证使用。
set -uo pipefail

BIN_DIR=/workspace/rustdesk-server/target/release
DATA_DIR=/workspace/artifacts/server
mkdir -p "$DATA_DIR"
cd "$DATA_DIR" || exit 1

start() {
  if [ -f hbbs.pid ] && kill -0 "$(cat hbbs.pid)" 2>/dev/null; then
    echo "hbbs 已在运行 (pid $(cat hbbs.pid))"
  else
    RUST_LOG="${RUST_LOG:-info}" "$BIN_DIR/hbbs" -r 172.17.0.1:21117 -p 21116 -k "" >hbbs.log 2>&1 &
    echo $! > hbbs.pid
    echo "hbbs started (pid $(cat hbbs.pid))"
  fi

  if [ -f hbbr.pid ] && kill -0 "$(cat hbbr.pid)" 2>/dev/null; then
    echo "hbbr 已在运行 (pid $(cat hbbr.pid))"
  else
    "$BIN_DIR/hbbr" -p 21117 -k "" >hbbr.log 2>&1 &
    echo $! > hbbr.pid
    echo "hbbr started (pid $(cat hbbr.pid))"
  fi
  sleep 2
}

stop() {
  for n in hbbs hbbr; do
    if [ -f "$n.pid" ]; then
      pid=$(cat "$n.pid")
      if kill -0 "$pid" 2>/dev/null; then
        kill "$pid" && echo "$n stopped (pid $pid)"
      fi
      rm -f "$n.pid"
    fi
  done
}

case "${1:-start}" in
  start) start ;;
  stop) stop ;;
  restart) stop; sleep 1; start ;;
  status) for n in hbbs hbbr; do [ -f "$n.pid" ] && kill -0 "$(cat "$n.pid")" 2>/dev/null && echo "$n running" || echo "$n stopped"; done ;;
  *) echo "用法: $0 {start|stop|restart|status}" ;;
esac
