#!/usr/bin/env bash
# 启动被控端实例 B（独立网络命名空间 + 独立用户 + 独立显示）。
# 为什么要这么麻烦：RustDesk 的 ID 由网卡 MAC 派生，同一台机器直接起第二个实例
# 会拿到相同的 ID；放进独立 netns 并换 veth MAC，才能得到第二个真实 ID。
#
# 前置：ip netns add rdb && veth pair 已建好（见 docs/本机验证记录.md）
set -euo pipefail

NETNS=rdb
USER_NAME=rdtest
HOME_DIR=/home/rdtest
DISP=:100

mkdir -p /tmp/rd-run

echo "== 启动 B 的 Xvfb ($DISP)"
if ! [ -f /tmp/rd-run/xvfb100.pid ] || ! kill -0 "$(cat /tmp/rd-run/xvfb100.pid)" 2>/dev/null; then
  Xvfb "$DISP" -screen 0 1600x900x24 -ac +extension GLX +render -noreset \
    > /tmp/rd-run/xvfb100.log 2>&1 &
  echo $! > /tmp/rd-run/xvfb100.pid
  sleep 2
fi

# 桌面放一个动态标识，方便在主控端画面里一眼确认"看到的是 B"
ip netns exec $NETNS setpriv --reuid=$USER_NAME --regid=$USER_NAME --init-groups \
  env HOME=$HOME_DIR DISPLAY=$DISP xterm -geometry 80x20+40+40 \
  -e bash -c 'while true; do clear; echo "=== REMOTE SCREEN B ==="; echo "ID: 501 203 239"; echo; date "+%Y-%m-%d %H:%M:%S"; sleep 1; done' \
  > /tmp/rd-run/xterm-b.log 2>&1 &
echo $! > /tmp/rd-run/xterm-b.pid

echo "== 启动 B 服务端"
ip netns exec $NETNS setpriv --reuid=$USER_NAME --regid=$USER_NAME --init-groups \
  env HOME=$HOME_DIR DISPLAY=$DISP /usr/share/rustdesk/rustdesk --server \
  > /tmp/rd-run/rd-b-server.log 2>&1 &
echo $! > /tmp/rd-run/rd-b-server.pid

sleep 5

echo "== 启动 B 界面"
ip netns exec $NETNS setpriv --reuid=$USER_NAME --regid=$USER_NAME --init-groups \
  env HOME=$HOME_DIR DISPLAY=$DISP /usr/share/rustdesk/rustdesk \
  > /tmp/rd-run/rd-b-gui.log 2>&1 &
echo $! > /tmp/rd-run/rd-b-gui.pid

sleep 6
echo "B 已启动，PID: server=$(cat /tmp/rd-run/rd-b-server.pid) gui=$(cat /tmp/rd-run/rd-b-gui.pid)"
