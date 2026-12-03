#!/usr/bin/env bash
# 客户端全量回归：端到端三场景 + 健壮性四组。
# 用法：env -u DISPLAY bash scripts/test-all.sh
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

fail=0

echo "########## 单元测试（协议/编解码/裁剪/自启动） ##########"
cargo test --manifest-path client/native/Cargo.toml --quiet || fail=1
cargo test --manifest-path client/android-core/Cargo.toml --quiet || fail=1
cargo test --manifest-path server/qzoj/Cargo.toml --quiet || fail=1

echo
echo "########## 托盘结构护栏（不依赖 Windows 即可验） ##########"
python3 scripts/tray-guard.py || fail=1

echo "########## 连接确认框护栏（信任勾选 + 布局） ##########"
python3 scripts/dialog-guard.py || fail=1

echo
echo "########## Android 交付物校验（JNI 符号/ABI/权限/组件） ##########"
python3 scripts/android-check.py || fail=1

echo
echo "########## 服务端管理（无限流量/设备详情/权益） ##########"
python3 scripts/server-admin-check.py || fail=1

echo
echo "########## 端到端（连接/拒绝/密码错） ##########"
pkill -x qzoj-server 2>/dev/null; pkill -f qingzhou-native 2>/dev/null; sleep 1
python3 scripts/e2e-ui.py || fail=1

echo
echo "########## 远程终端与端口转发（真会话里跑通） ##########"
pkill -x qzoj-server 2>/dev/null; pkill -f qingzhou-native 2>/dev/null; sleep 1
python3 scripts/tools-check.py || fail=1

echo
echo "########## 跨网中继配对（直连失败后双方配对，真连一遍） ##########"
pkill -x qzoj-server 2>/dev/null; pkill -f qingzhou-native 2>/dev/null; sleep 1
python3 scripts/relay-check.py || fail=1

echo
echo "########## 网页被控（WebSocket 桥接/限速/白名单） ##########"
pkill -x qzoj-server 2>/dev/null; pkill -f qingzhou-native 2>/dev/null; sleep 1
python3 scripts/web-check.py || fail=1

echo
echo "########## 健壮性（退出/最小化/重连/重复启动） ##########"
pkill -x qzoj-server 2>/dev/null; pkill -f qingzhou-native 2>/dev/null; sleep 1
python3 scripts/robustness.py || fail=1

echo
if [ "$fail" -eq 0 ]; then echo "全部通过"; else echo "有失败项，见上"; fi
exit "$fail"
