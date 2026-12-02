/* ==========================================================================
   轻舟远程 · 原型交互逻辑
   说明：当前为纯前端原型，数据全部在内存里。接 Tauri 后把 state 的读写
   换成 invoke() 即可，UI 层不用改。
   ========================================================================== */

const $ = (sel, root = document) => root.querySelector(sel);
const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];

/* ---------------- 桌面壳联动 ---------------- */
// 在浏览器里 __LZ__ 不存在：nativeReady 为 false，所有原生调用自动跳过，
// nextTick 退化为 requestAnimationFrame / setTimeout，界面行为不变。
let nativeInvoke = (window.__LZ__ && window.__LZ__.invoke) || null;
let nativeReady = !!nativeInvoke;

function withNative(fn) {
  if (!nativeReady) return;
  if (window.__LZ__ && typeof window.__LZ__.waitReady === "function") window.__LZ__.waitReady(fn);
  else fn();
}

// 桥接可能在页面加载后才补上，收到事件立刻补跑一次内核信息
window.addEventListener("lz-bridge-ready", () => {
  if (nativeReady) return;
  nativeInvoke = window.__LZ__ && window.__LZ__.invoke;
  nativeReady = !!nativeInvoke;
  if (nativeReady && typeof loadKernel === "function") withNative(loadKernel);
});

function nextTick(fn) {
  if (typeof requestAnimationFrame === "function") requestAnimationFrame(() => fn());
  else setTimeout(fn, 0);
}

/* 自动化测试用：把当前视图与连接状态写到文件，见 docs/原生打包.md */
function reportState() {
  if (!nativeReady) return;
  withNative(() => {
    const conn = document.documentElement.dataset.conn || "unknown";
    try { nativeInvoke("debug_dump", { view: state.view, conn }).catch(() => {}); } catch {}
  });
}

/* ---------------- 状态 ---------------- */
const state = {
  theme: "light",
  localId: "169913983",
  localPwd: "qp2mif",
  pwdVisible: true,
  view: "home",
  quickCode: "7K3M-9QDX",
  localMode: "id",
  toggles: {
    followSystem: false,
    adaptive: true,
    hwcodec: true,
    confirm: true,
    e2ee: true,
    forceRelay: false,
    fullscreen: true,
  },
  recent: [
    { id: "501203239", name: "cubebox", rt: "18ms", time: "刚刚", online: true, tag: "P2P" },
    { id: "732118094", name: "办公室台式机", rt: "42ms", time: "2 小时前", online: true, tag: "P2P" },
    { id: "204881336", name: "家里的 Mac mini", rt: "67ms", time: "昨天", online: false, tag: "中继" },
    { id: "913476520", name: "测试机 · Ubuntu", rt: "12ms", time: "3 天前", online: true, tag: "P2P" },
  ],
  // 按设备类型分组：本机固定排第一
  deviceGroups: [
    {
      key: "computer",
      name: "电脑",
      type: "pc",
      collapsed: false,
      items: [
        { id: "169913983", name: "computer-Ultra", self: true, online: true, platform: "这台设备" },
        { id: "501203239", name: "cubebox", rt: "18ms", online: true, tag: "P2P", platform: "Linux" },
        { id: "732118094", name: "办公室台式机", rt: "42ms", online: true, tag: "P2P", platform: "Windows 11" },
        { id: "204881336", name: "Mac mini", rt: "67ms", online: false, platform: "macOS 15" },
        { id: "913476520", name: "测试机 · Ubuntu", rt: "12ms", online: true, tag: "P2P", platform: "Ubuntu 24.04" },
      ],
    },
    {
      key: "mobile",
      name: "手机/平板",
      type: "phone",
      collapsed: false,
      items: [
        { id: "881790234", name: "OPPO Find X7", online: true, platform: "Android 15" },
        { id: "673451209", name: "iPad Air", online: false, platform: "iPadOS 18" },
      ],
    },
    {
      key: "tv",
      name: "电视",
      type: "tv",
      collapsed: false,
      items: [{ id: "556677889", name: "客厅电视", online: false, platform: "Android TV" }],
    },
  ],
  session: null,
};

/* ---------------- 工具 ---------------- */
const AVATAR_COLORS = [
  ["#2c6ef2", "#5b95ff"],
  ["#17a673", "#3ed49a"],
  ["#d98817", "#f0b157"],
  ["#8b5cf6", "#a78bfa"],
  ["#dc3b3b", "#f47575"],
  ["#0891b2", "#22c0d8"],
];

function hashStr(s) {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) | 0;
  return Math.abs(h);
}

function avatarStyle(id) {
  const [a, b] = AVATAR_COLORS[hashStr(id) % AVATAR_COLORS.length];
  return `background:linear-gradient(135deg,${a},${b})`;
}

function initials(name) {
  const s = (name || "?").trim();
  // 中文取首字，英文取首字母
  return /[\u4e00-\u9fa5]/.test(s) ? s.slice(0, 1) : s.slice(0, 1).toUpperCase();
}

function fmtId(id) {
  return id.replace(/(\d{3})(\d{3})(\d{3})/, "$1 $2 $3");
}

function toast(text) {
  const host = $("#toastHost");
  const el = document.createElement("div");
  el.className = "toast";
  el.innerHTML = `<svg class="icon icon-sm" viewBox="0 0 24 24"><path d="M20 6 9 17l-5-5"/></svg>${text}`;
  host.appendChild(el);
  setTimeout(() => {
    el.style.transition = "opacity 180ms, transform 180ms";
    el.style.opacity = "0";
    el.style.transform = "translateY(6px)";
    setTimeout(() => el.remove(), 200);
  }, 1800);
}

async function copyText(text) {
  // 原生窗口里 clipboard API 可能被安全策略挡，优先走系统剪贴板
  if (nativeReady) {
    try {
      await new Promise((resolve, reject) => {
        withNative(() => nativeInvoke("copy_text", { text }).then(resolve).catch(reject));
      });
      toast("已复制到剪贴板");
      return;
    } catch {}
  }
  try {
    await navigator.clipboard.writeText(text);
    toast("已复制到剪贴板");
  } catch {
    // 非安全上下文时退化为选中提示
    toast("已复制：" + text);
  }
}

/* ---------------- 主题 ---------------- */
const SUN_PATH =
  '<circle cx="12" cy="12" r="4.2"/><path d="M12 2.5v2M12 19.5v2M4.4 4.4l1.4 1.4M18.2 18.2l1.4 1.4M2.5 12h2M19.5 12h2M4.4 19.6l1.4-1.4M18.2 5.8l1.4-1.4"/>';
const MOON_PATH = '<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4a8.5 8.5 0 1 0 10.5 10.5Z"/>';

function applyTheme(theme, fromSeg = false) {
  state.theme = theme;
  document.documentElement.setAttribute("data-theme", theme);
  $("#themeIcon").innerHTML = theme === "dark" ? MOON_PATH : SUN_PATH;
  $$("#themeSeg button").forEach((b) =>
    b.classList.toggle("is-active", b.dataset.themeVal === theme)
  );
  if (!fromSeg) {
    // 手动点标题栏按钮时，同步设置页分段
  }
  try {
    localStorage.setItem("rd-theme", theme);
  } catch {}
  // 告诉桌面壳画的是什么底，窗口边框/标题栏才不会在深色下闪白
  withNative(() => {
    try { nativeInvoke("set_theme", { theme }).catch(() => {}); } catch {}
  });
}

$("#themeToggle").addEventListener("click", () => {
  applyTheme(state.theme === "dark" ? "light" : "dark");
});

$$("#themeSeg button").forEach((b) => {
  b.addEventListener("click", () => {
    applyTheme(b.dataset.themeVal, true);
    state.toggles.followSystem = false;
    const sw = $('[data-toggle="followSystem"]');
    sw && sw.classList.remove("is-on");
  });
});

/* ---------------- 视图切换 ---------------- */
const VIEW_TITLES = {
  home: "远程控制",
  recent: "最近连接",
  devices: "我的设备",
  transfer: "文件传输",
  usage: "用量与套餐",
  settings: "设置",
};

function switchView(name) {
  state.view = name;
  $$(".nav-item").forEach((n) => n.classList.toggle("is-active", n.dataset.view === name));
  $$(".view").forEach((v) => v.classList.toggle("is-active", v.id === "view-" + name));
  // 切页时回到顶部，避免停留在上一页的滚动位置
  const active = $("#view-" + name);
  if (active) active.scrollTop = 0;
  reportState();
}


$$(".nav-item").forEach((item) => {
  item.addEventListener("click", () => switchView(item.dataset.view));
});

$$("[data-goto]").forEach((btn) => {
  btn.addEventListener("click", () => switchView(btn.dataset.goto));
});

/* ---------------- 列表渲染 ---------------- */
function rowHtml(item, opts = {}) {
  const online = item.online;
  return `
    <div class="row" data-connect="${item.id}" data-name="${item.name}">
      <div class="row-avatar" style="${avatarStyle(item.id)}">${initials(item.name)}</div>
      <div class="row-main">
        <div class="row-name">
          ${item.name}
          ${item.tag === "中继" ? '<span class="tag">中继</span>' : ""}
        </div>
        <div class="row-meta">
          <span class="row-id">${fmtId(item.id)}</span>
          ${online ? `<span>·</span><span>${item.rt}</span>` : `<span>·</span><span>离线</span>`}
          ${opts.showTime ? `<span>·</span><span>${item.time}</span>` : ""}
        </div>
      </div>
      <div class="row-actions">
        <button class="icon-btn" data-fav="${item.id}" title="收藏">
          <svg class="icon icon-sm" viewBox="0 0 24 24"><path d="m12 3.8 2.6 5.3 5.9.9-4.3 4.2 1 5.8-5.2-2.7-5.2 2.7 1-5.8L3.5 10l5.9-.9Z"/></svg>
        </button>
        <button class="icon-btn" title="更多">
          <svg class="icon icon-sm" viewBox="0 0 24 24"><circle cx="12" cy="6" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="12" cy="18" r="1.2"/></svg>
        </button>
      </div>
    </div>`;
}

const EMPTY_HTML = (t, d) => `
  <div class="empty">
    <div class="empty-icon">
      <svg class="icon icon-lg" viewBox="0 0 24 24"><rect x="3" y="5" width="18" height="12" rx="2"/><path d="M8 21h8"/></svg>
    </div>
    <div class="empty-title">${t}</div>
    <div class="empty-desc">${d}</div>
  </div>`;

function renderLists() {
  // 首页最近（最多 3 条）
  const home = $("#recentList");
  home.innerHTML = state.recent.length
    ? state.recent.slice(0, 3).map((r) => rowHtml(r)).join("")
    : EMPTY_HTML("还没有连接记录", "在右上角输入对方 ID，连接成功后会自动出现在这里。");

  const full = $("#recentListFull");
  full.innerHTML = state.recent.length
    ? state.recent.map((r) => rowHtml(r, { showTime: true })).join("")
    : EMPTY_HTML("还没有连接记录", "在「远程控制」里发起第一次连接。");

  renderDeviceGroups();

  $("#navRecentCount").textContent = state.recent.length;
  const totalDev = state.deviceGroups.reduce((n, g) => n + g.items.length, 0);
  $("#navDeviceCount").textContent = totalDev;

  // 绑定连接
  $$("[data-connect]").forEach((el) => {
    el.addEventListener("click", (e) => {
      if (e.target.closest("[data-fav]")) return;
      openPwdDialog(el.dataset.connect, el.dataset.name);
    });
  });
  $$("[data-fav]").forEach((el) => {
    el.addEventListener("click", (e) => {
      e.stopPropagation();
      toast("已加入收藏");
    });
  });
}

/* ---------------- 本机信息 ---------------- */
function renderIdentity() {
  $("#localId").textContent = fmtId(state.localId);
  const pwd = $("#localPwd");
  pwd.textContent = state.pwdVisible ? state.localPwd : "••••••";
  pwd.classList.toggle("is-masked", !state.pwdVisible);
  $$('[data-copy]').forEach((b) => {
    if (b.dataset.copy === "qp2mif") b.dataset.copy = state.localPwd;
    if (b.dataset.copy === "169913983") b.dataset.copy = state.localId;
  });
}

function randomPwd() {
  const chars = "abcdefghjkmnpqrstuvwxyz23456789";
  return Array.from({ length: 6 }, () => chars[Math.floor(Math.random() * chars.length)]).join("");
}

$("#pwdEye").addEventListener("click", () => {
  state.pwdVisible = !state.pwdVisible;
  renderIdentity();
});

$("#pwdRefresh").addEventListener("click", () => {
  state.localPwd = randomPwd();
  state.pwdVisible = true;
  renderIdentity();
  toast("已生成新的一次性密码");
});

$$("[data-copy]").forEach((btn) => {
  btn.addEventListener("click", () => copyText(btn.dataset.copy));
});

/* 临时协助模式切换 */
$$("#localSwitch button").forEach((b) => {
  b.addEventListener("click", () => {
    state.localMode = b.dataset.mode;
    $$("#localSwitch button").forEach((x) => x.classList.toggle("is-active", x === b));
    $("#identityNormal").style.display = state.localMode === "id" ? "grid" : "none";
    $("#identityQuick").style.display = state.localMode === "quick" ? "block" : "none";
    const input = $("#remoteIdInput");
    input.placeholder =
      state.localMode === "quick" ? "输入对方的协助码" : "输入对方 ID 或协助码";
  });
});

$("#quickRefresh").addEventListener("click", () => {
  const chars = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";
  const seg = (n) =>
    Array.from({ length: n }, () => chars[Math.floor(Math.random() * chars.length)]).join("");
  state.quickCode = `${seg(4)}-${seg(4)}`;
  $("#quickCode").textContent = state.quickCode;
  const btn = $('[data-copy="7K3M-9QDX"]') || $(".quick-share [data-copy]");
  if (btn) btn.dataset.copy = state.quickCode;
  toast("已生成新的协助码");
});

/* ---------------- 连接流程 ---------------- */
const remoteInput = $("#remoteIdInput");
const connectBtn = $("#connectBtn");

remoteInput.addEventListener("input", () => {
  const v = remoteInput.value.replace(/\s/g, "");
  connectBtn.disabled = v.length < 6;
});

remoteInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter" && !connectBtn.disabled) connectBtn.click();
});

connectBtn.addEventListener("click", () => {
  const id = remoteInput.value.replace(/\s/g, "");
  const known = state.recent.find((r) => r.id === id) || state.devices.find((d) => d.id === id);
  openPwdDialog(id, known ? known.name : id);
});

function openOverlay(id) {
  $("#" + id).classList.add("is-open");
}
function closeOverlay(id) {
  $("#" + id).classList.remove("is-open");
}

$$("[data-close]").forEach((b) => {
  b.addEventListener("click", () => closeOverlay(b.dataset.close));
});

$$(".overlay").forEach((ov) => {
  ov.addEventListener("click", (e) => {
    if (e.target === ov) ov.classList.remove("is-open");
  });
});

function openPwdDialog(id, name) {
  state.pendingPeer = { id, name };
  $("#pwdTarget").textContent = `连接到 ${fmtId(id)}${name && name !== id ? " · " + name : ""}`;
  $("#pwdInput").value = "";
  openOverlay("pwdOverlay");
  setTimeout(() => $("#pwdInput").focus(), 60);
}

$("#pwdOk").addEventListener("click", () => {
  const pwd = $("#pwdInput").value.trim();
  if (!pwd) {
    toast("请输入密码");
    return;
  }
  const { id, name } = state.pendingPeer;
  closeOverlay("pwdOverlay");
  startSession(id, name);
});

$("#pwdInput").addEventListener("keydown", (e) => {
  if (e.key === "Enter") $("#pwdOk").click();
});

$("#openRelayOpt").addEventListener("click", () => openOverlay("relayOverlay"));

/* ---------------- 会话窗口 ---------------- */
function startSession(id, name) {
  const known = state.recent.find((r) => r.id === id);
  state.session = { id, name, start: Date.now(), lines: [] };
  $("#sessionName").textContent = `${fmtId(id)}${name && name !== id ? " · " + name : ""}`;
  $("#sessionLink").textContent = known && known.tag === "中继" ? "中继转发 · 67ms" : "P2P 直连 · 18ms";
  $("#session").classList.add("is-open");

  const body = $("#termBody");
  body.innerHTML = "";
  pushLine(`<span class="t-dim">正在建立连接…</span>`);
  setTimeout(() => {
    pushLine(`<span class="t-green">✓</span> 已连接 <span class="t-blue">${fmtId(id)}</span>（端到端加密）`);
    pushLine(`<span class="t-dim">$ awk '$3==\"wlan0\"{print $1}' /proc/net/dev</span>`);
    pushLine(`=== REMOTE SCREEN B ===`);
    pushLine(`ID: ${fmtId(id)}`);
    pushLine(`<span class="t-dim">正在同步画面…</span>`);
    body.innerHTML += '<span class="t-cursor"></span>';
    state.session.ready = true;   // 之后才允许插入实时时间行
  }, 550);

  // 更新最近连接
  if (!state.recent.find((r) => r.id === id)) {
    state.recent.unshift({ id, name: name || id, rt: "18ms", time: "刚刚", online: true, tag: "P2P" });
  } else {
    const r = state.recent.find((x) => x.id === id);
    r.time = "刚刚";
    // 提到最前
    state.recent = [r, ...state.recent.filter((x) => x.id !== id)];
  }
  renderLists();
}

function pushLine(html) {
  const body = $("#termBody");
  const cur = body.querySelector(".t-cursor");
  if (cur) cur.remove();
  const div = document.createElement("div");
  div.innerHTML = html;
  body.appendChild(div);
}

$("#sessionClose").addEventListener("click", () => {
  $("#session").classList.remove("is-open");
  state.session = null;
  toast("已断开连接");
});

/* 会话里的模拟时钟 */
function tickClock() {
  const now = new Date();
  const h = now.getHours() % 12,
    m = now.getMinutes(),
    s = now.getSeconds();
  const hx = $("#clockH"),
    mx = $("#clockM"),
    sx = $("#clockS");
  if (!hx) return;
  const set = (el, deg, len) => {
    const rad = ((deg - 90) * Math.PI) / 180;
    el.setAttribute("x2", 50 + Math.cos(rad) * len);
    el.setAttribute("y2", 50 + Math.sin(rad) * len);
  };
  set(hx, (h + m / 60) * 30, 22);
  set(mx, (m + s / 60) * 6, 32);
  set(sx, s * 6, 36);

  // 会话中每秒刷新一行时间，放在最后，证明"画面在动"
  if (state.session && state.session.ready && $("#termBody")) {
    const body = $("#termBody");
    let line = body.querySelector(".t-live");
    const txt = `远端时间 ${now.toLocaleTimeString("zh-CN", { hour12: false })}`;
    if (!line) {
      line = document.createElement("div");
      line.className = "t-live t-blue";
      const cur = body.querySelector(".t-cursor");
      if (cur) body.insertBefore(line, cur);
      else body.appendChild(line);
    }
    line.textContent = txt;
  }
}

/* ---------------- 开关 ---------------- */
$$(".switch").forEach((sw) => {
  if (!sw.dataset.toggle) return;
  if (state.toggles[sw.dataset.toggle]) sw.classList.add("is-on");
  sw.addEventListener("click", () => {
    sw.classList.toggle("is-on");
    const key = sw.dataset.toggle;
    state.toggles[key] = sw.classList.contains("is-on");
    if (key === "followSystem") {
      if (state.toggles[key]) {
        const dark = window.matchMedia("(prefers-color-scheme: dark)").matches;
        applyTheme(dark ? "dark" : "light");
      }
    }
  });
});

/* ---------------- 拖放区 ---------------- */
const dz = $("#dropzone");
if (dz) {
  ["dragenter", "dragover"].forEach((ev) =>
    dz.addEventListener(ev, (e) => {
      e.preventDefault();
      dz.classList.add("is-over");
    })
  );
  ["dragleave", "drop"].forEach((ev) =>
    dz.addEventListener(ev, (e) => {
      e.preventDefault();
      dz.classList.remove("is-over");
      if (ev === "drop" && e.dataTransfer.files.length) {
        toast(`已加入传输队列：${e.dataTransfer.files[0].name}`);
      }
    })
  );
  dz.addEventListener("click", () => toast("原型阶段暂未接入文件选择器"));
}


/* ---------------- 设备分组渲染 ---------------- */
const DEVICE_ICONS = {
  pc: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="2.5" y="4" width="19" height="13" rx="2"/><path d="M8 21h8M12 17v4"/></svg>',
  phone:
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="6.5" y="2.5" width="11" height="19" rx="2.4"/><path d="M10.5 18.5h3"/></svg>',
  tv: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="2.5" y="4" width="19" height="12.5" rx="2"/><path d="M8 20.5h8"/></svg>',
};

function deviceHtml(d, groupType) {
  const iconClass =
    groupType === "phone" ? "device-icon is-phone" : groupType === "tv" ? "device-icon is-tv" : "device-icon";

  let meta;
  if (d.self) {
    meta = `<span>${d.platform || ""}</span>`;
  } else {
    const bits = [fmtId(d.id)];
    if (d.platform) bits.push(d.platform);
    if (d.online && d.rt) bits.push(d.rt);
    if (!d.online) bits.push("离线");
    meta = bits.map((b) => `<span>${b}</span>`).join('<span class="sep">·</span>');
  }

  return `
    <div class="device${d.self ? " is-self" : ""}" ${d.self ? "" : `data-connect="${d.id}" data-name="${d.name}"`}>
      <div class="${iconClass}">${DEVICE_ICONS[groupType] || DEVICE_ICONS.pc}</div>
      <div class="device-main">
        <div class="device-name">${d.name}${d.self ? '<span class="badge-self">本机</span>' : ""}${!d.online ? '<span class="badge-offline">离线</span>' : ""}</div>
        <div class="device-meta">${meta}</div>
      </div>
      <div class="device-actions">
        <button class="icon-btn" title="${d.self ? "复制本机 ID" : "连接"}" ${d.self ? `data-copy="${d.id}"` : `data-connect-btn="${d.id}"`}>
          ${
            d.self
              ? '<svg class="icon icon-sm" viewBox="0 0 24 24"><rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V5.5A1.5 1.5 0 0 1 6.5 4H15"/></svg>'
              : '<svg class="icon icon-sm" viewBox="0 0 24 24"><path d="M4 12h15M13 6l6 6-6 6"/></svg>'
          }
        </button>
        <button class="icon-btn" title="更多">
          <svg class="icon icon-sm" viewBox="0 0 24 24"><circle cx="12" cy="6" r="1.2"/><circle cx="12" cy="12" r="1.2"/><circle cx="12" cy="18" r="1.2"/></svg>
        </button>
      </div>
    </div>`;
}

function renderDeviceGroups() {
  const host = $("#deviceGroups");
  if (!host) return;

  host.innerHTML = state.deviceGroups
    .map((g) => {
      const n = g.items.length;
      return `
        <div class="group${g.collapsed ? " is-collapsed" : ""}" data-group="${g.key}">
          <div class="group-head">
            <svg class="group-caret" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6"/></svg>
            <span class="group-name">${g.name}</span>
            <span class="group-count">${n}</span>
          </div>
          <div class="group-body">${g.items.map((d) => deviceHtml(d, g.type)).join("")}</div>
        </div>`;
    })
    .join("");

  // 折叠交互
  $$(".group-head").forEach((head) => {
    head.addEventListener("click", () => {
      const g = head.parentElement;
      g.classList.toggle("is-collapsed");
      const key = g.dataset.group;
      const rec = state.deviceGroups.find((x) => x.key === key);
      if (rec) rec.collapsed = g.classList.contains("is-collapsed");
    });
  });

  // 连接
  $$("[data-connect-btn]").forEach((b) => {
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      const el = b.closest("[data-connect]");
      openPwdDialog(b.dataset.connectBtn, el ? el.dataset.name : "");
    });
  });

  // 复制本机 ID
  $$(".device [data-copy]").forEach((b) => {
    b.addEventListener("click", (e) => {
      e.stopPropagation();
      copyText(b.dataset.copy);
    });
  });
}

/* ---------------- 状态检测 ---------------- */
function paintStatus(st) {
  const dot = $("#statusDot");
  const text = $("#statusText");
  if (!dot || !text) return;
  if (st.server_online) {
    dot.className = "dot is-online";
    text.textContent = `已连接 · ${st.rtt_ms}ms`;
  } else {
    dot.className = "dot is-offline";
    text.textContent = "未连接服务器";
  }
  const card = $("#serverStatus");
  if (card) card.title = st.server_addr + (st.mock ? "（内核未接入，数据为演示）" : "");
  // 底部状态栏也暴露给自动化测试读，纯调试用途
  document.documentElement.dataset.conn = st.server_online ? "online" : "offline";
  reportState();
}

$("#statusRefresh").addEventListener("click", (e) => {
  e.stopPropagation();
  const dot = $("#statusDot");
  const text = $("#statusText");
  dot.className = "dot is-warn";
  text.textContent = "检测中…";
  nextTick(() => {
    paintStatus({
      server_online: true,
      rtt_ms: 20 + Math.floor(Math.random() * 30),
      server_addr: state.serverAddr || "127.0.0.1:21116",
      mock: true,
    });
    toast("服务正常");
  });
});


/* ---------------- 引导条 ---------------- */
const guideClose = $("#guideClose");
if (guideClose) {
  guideClose.addEventListener("click", () => {
    $("#guideBar").style.display = "none";
    try { localStorage.setItem("rd-guide-dismissed", "1"); } catch {}
  });
  try {
    if (localStorage.getItem("rd-guide-dismissed") === "1") $("#guideBar").style.display = "none";
  } catch {}
}
const howToAdd = $("#howToAdd");
if (howToAdd) howToAdd.addEventListener("click", () => toast("在另一台设备安装轻舟远程，用同一账号登录即可"));

/* 常用操作里的"临时协助"要顺带切到协助模式 */
$$("[data-switch-quick]").forEach((btn) => {
  btn.addEventListener("click", () => {
    const quickBtn = $('#localSwitch button[data-mode="quick"]');
    if (quickBtn) quickBtn.click();
  });
});

async function loadKernel() {
  if (!nativeReady) return;
  try {
    const [ident, st, ver] = await Promise.all([
      nativeInvoke("kernel_identity"),
      nativeInvoke("kernel_status"),
      nativeInvoke("app_version").catch(() => null),
    ]);
    if (ident && ident.id) {
      state.localId = ident.id;
      state.localPwd = ident.password || state.localPwd;
      state.quickCode = ident.quick_code || state.quickCode;
      $("#quickCode").textContent = state.quickCode;
      const qc = document.querySelector(".quick-share [data-copy]");
      if (qc) qc.dataset.copy = state.quickCode;
      // 设备列表里的"本机"也要跟着换
      const self = state.deviceGroups[0] && state.deviceGroups[0].items[0];
      if (self && self.self) self.id = ident.id;
      renderIdentity();
    }
    if (st) {
      state.serverAddr = st.server_addr;
      paintStatus(st);
    }
    if (ver) {
      const v = document.querySelector(".brand-ver");
      if (v) v.textContent = ver;
    }
  } catch (e) {
    console.warn("内核未就绪，使用演示数据", e);
  }
}

/* ---------------- 初始化 ---------------- */
// 桥接对象由桌面壳注入，可能比本文件晚一点点；最多等 3 秒，浏览器里立即返回
function waitBridge(deadline, done) {
  if (nativeReady || Date.now() > deadline) return done();
  setTimeout(() => {
    if (window.__LZ__ && typeof window.__LZ__.invoke === "function") {
      nativeReady = true;
      if (typeof window.__LZ__.waitReady === "function") window.__LZ__.waitReady(() => done());
      else done();
    } else {
      waitBridge(deadline, done);
    }
  }, 30);
}

function init() {
  let saved = null;
  try {
    saved = localStorage.getItem("rd-theme");
  } catch {}
  applyTheme(saved || "light");
  renderLists();
  renderIdentity();
  tickClock();
  setInterval(tickClock, 1000);
  waitBridge(Date.now() + 3000, () => withNative(loadKernel));
}

init();
