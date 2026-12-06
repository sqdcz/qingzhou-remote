#!/usr/bin/env bash
# 轻舟远程 · 服务端一键部署（Linux）
#
#   sudo ./install-server.sh                      # 默认装在 /opt/qingzhou，端口 21116/21117/8080
#   sudo QZOJ_SECRET='换成随机长串' ./install-server.sh
#
# 做的事：建用户 → 装二进制 → 生成配置 → 装 systemd → 起服务 → 自检
set -euo pipefail

APP=qingzhou
DIR=/opt/qingzhou
SVC=qingzhou-server
BIN_SRC="${1:-./qzoj-server}"
SECRET="${QZOJ_SECRET:-}"
ADMIN_TOKEN="${QZOJ_ADMIN_TOKEN:-}"
PUBLIC_HOST="${QZOJ_PUBLIC:-}"

die() { echo "错误：$*" >&2; exit 1; }

[[ $EUID -eq 0 ]] || die "请用 sudo 运行"
for existing in "$DIR/server.env" "$DIR/qzoj-server" "$DIR/data/qzoj.db" "/etc/systemd/system/$SVC.service"; do
  [[ ! -e "$existing" && ! -L "$existing" ]] || die "已存在部署文件 $existing。请使用 upgrade-server.py 升级，保留原配置。"
done
[[ -f "$BIN_SRC" ]] || die "找不到服务端二进制：$BIN_SRC（把 qzoj-server 放在同目录，或作为第一个参数传路径）"

# —— 0. 架构校验 ——
# 以前碰到过「在 ARM 机器上装 x86 包，systemd 报 Exec format error」，
# 日志里只有一句看不懂的内核错误。这里提前拦下来，把话说明白。
HOST_ARCH="$(uname -m)"
BIN_DESC="$(file -b "$BIN_SRC" 2>/dev/null || echo '未知')"
case "$HOST_ARCH" in
  x86_64|amd64)  WANT="x86-64" ;;
  aarch64|arm64) WANT="ARM aarch64" ;;
  *)             WANT="" ;;
esac
if [[ -n "$WANT" ]] && [[ "$BIN_DESC" != *"$WANT"* ]]; then
  echo "错误：这个二进制和本机架构对不上" >&2
  echo "  本机架构：$HOST_ARCH（需要 $WANT）" >&2
  echo "  二进制：  $BIN_DESC" >&2
  echo >&2
  if [[ "$HOST_ARCH" == "aarch64" || "$HOST_ARCH" == "arm64" ]]; then
    echo "  请用 ARM 版本的安装包：轻舟远程-服务端-Linux-ARM64.zip" >&2
  else
    echo "  请用 x86_64 版本的安装包：轻舟远程-服务端-Linux.zip" >&2
  fi
  exit 1
fi
echo "==> 架构校验通过：$HOST_ARCH / $WANT"

# —— 1. 随机密钥：不让人用默认值上线 ——
rand() { head -c 32 /dev/urandom | sha256sum | cut -c1-48; }
[[ -n "$SECRET" ]] || SECRET="$(rand)"
[[ -n "$ADMIN_TOKEN" ]] || ADMIN_TOKEN="$(rand)"

# 对外地址：没指定就取本机第一个公网 IP
if [[ -z "$PUBLIC_HOST" ]]; then
  PUBLIC_HOST="$(ip -4 route get 1.1.1.1 2>/dev/null | awk '{for(i=1;i<=NF;i++) if($i=="src") print $(i+1)}' | head -1)"
  [[ -n "$PUBLIC_HOST" ]] || PUBLIC_HOST="127.0.0.1"
fi

echo "==> 安装目录：$DIR"
echo "==> 对外地址：$PUBLIC_HOST"

# —— 2. 用户与目录 ——
id -u "$APP" >/dev/null 2>&1 || useradd -r -s /usr/sbin/nologin "$APP"
install -d -o "$APP" -g "$APP" "$DIR" "$DIR/data"
install -m 0755 -o root -g root "$BIN_SRC" "$DIR/qzoj-server"

# —— 3. 配置（600，只有服务能读）——
cat >"$DIR/server.env" <<EOF
QZOJ_LISTEN=0.0.0.0
QZOJ_PUBLIC=$PUBLIC_HOST
QZOJ_SIGNAL_PORT=21116
QZOJ_RELAY_PORT=21117
QZOJ_DATA_PORT=21118
QZOJ_API_PORT=8080
QZOJ_SECRET=$SECRET
QZOJ_ADMIN_TOKEN=$ADMIN_TOKEN
QZOJ_DB=$DIR/data/qzoj.db
QZOJ_LOG=$DIR/data/server.log
EOF
chown root:"$APP" "$DIR/server.env"
chmod 0640 "$DIR/server.env"

# —— 4. systemd ——
cat >"/etc/systemd/system/$SVC.service" <<EOF
[Unit]
Description=轻舟远程 服务端（信令 + 中继 + 管理后台）
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
User=$APP
Group=$APP
WorkingDirectory=$DIR
EnvironmentFile=$DIR/server.env
ExecStart=$DIR/qzoj-server all
Restart=always
RestartSec=3
# 安全加固：只给必要权限
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=$DIR/data
LimitNOFILE=65535

[Install]
WantedBy=multi-user.target
EOF

systemctl daemon-reload
systemctl enable --now "$SVC"

# —— 5. 自检 ——
echo "==> 等待启动…"
sleep 2
if ! systemctl is-active --quiet "$SVC"; then
  echo "启动失败，最后 30 行日志："
  journalctl -u "$SVC" -n 30 --no-pager
  exit 1
fi

echo "==> 端口监听："
ss -lntp | grep -E ':(21116|21117|8080)\b' || echo "  （没看到端口，检查日志）"

echo "==> 管理接口自检："
if curl -fsS -H "Authorization: Bearer $ADMIN_TOKEN" "http://127.0.0.1:8080/api/overview" >/dev/null; then
  echo "  OK"
else
  echo "  管理接口无响应，看 journalctl -u $SVC -n 50"
fi

cat <<EOF

================ 部署完成 ================

管理后台：http://$PUBLIC_HOST:8080
  登录令牌：$ADMIN_TOKEN

客户端填的地址：$PUBLIC_HOST
  （设置 → 连接 → 服务器地址，只填 IP 会自动补 :21116）

密钥已写入 $DIR/server.env（权限 640）
  QZOJ_SECRET 泄露＝别人能伪造中继令牌，务必离线备份并保密

常用命令：
  systemctl status $SVC
  systemctl restart $SVC
  journalctl -u $SVC -f
  ss -lntp | grep -E '21116|21117|8080'

防火墙只需开三个 TCP 端口（不需要 UDP）：
  21116 信令 / 21117 中继 / 8080 管理后台

==========================================
EOF
