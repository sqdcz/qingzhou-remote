// The upstream Web client owns the session after the user chooses its server.
const nodeForm = document.getElementById("provider-node");
const nodeAddress = document.getElementById("signaling-url");
const nodeButton = document.getElementById("select-node");
const feedback = document.getElementById("node-feedback");
const params = new URLSearchParams(location.hash.slice(1));
const parallel = params.get("mode") === "parallel";
const presets = params.getAll("server");
if (presets.length) {
  nodeAddress.value = presets.join("\n");
  history.replaceState(null, "", location.pathname);
}

function parseEndpoints(value) {
  const urls = value.split(/\s+/).filter(Boolean).map(text => {
    const endpoint = new URL(text);
    if (endpoint.protocol !== "wss:" || endpoint.username || endpoint.password || endpoint.search || endpoint.hash) throw new Error();
    return endpoint.href;
  });
  if (!urls.length || urls.length > 32) throw new Error();
  return [...new Set(urls)];
}

// Only anonymous login messages are sent while probing. Each temporary identity
// is discarded when a winner is found or the probe times out.
function probeEndpoint(address, signal) {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(address);
    const cancel = () => finish(false);
    const timer = setTimeout(cancel, 5000);
    function finish(ok) {
      clearTimeout(timer);
      signal.removeEventListener("abort", cancel);
      socket.onclose = socket.onerror = socket.onmessage = socket.onopen = null;
      socket.close();
      if (ok) resolve(address);
      else reject(new Error("CrossDesk login unavailable"));
    }
    signal.addEventListener("abort", cancel, { once: true });
    socket.onopen = () => socket.send(JSON.stringify({ type: "login", user_id: "web" }));
    socket.onerror = socket.onclose = cancel;
    socket.onmessage = event => {
      let message;
      try { message = JSON.parse(event.data); } catch { return; }
      if (message?.type === "login") finish(message.status !== "fail" && typeof message.user_id === "string" && !!message.user_id.trim().split("@")[0]);
    };
  });
}

async function selectEndpoint(addresses) {
  if (addresses.length === 1) return addresses[0];
  const controller = new AbortController();
  try {
    if (parallel) return await Promise.any(addresses.map(address => probeEndpoint(address, controller.signal)));
    for (const address of addresses) {
      try { return await probeEndpoint(address, controller.signal); } catch { /* try the next selected node */ }
    }
    throw new Error("No available node");
  } finally {
    controller.abort();
  }
}

nodeForm.addEventListener("submit", async event => {
  event.preventDefault();
  if (nodeButton.disabled) return;
  if (CONFIG.signalingUrl) {
    location.reload();
    return;
  }
  let addresses;
  try { addresses = parseEndpoints(nodeAddress.value); } catch {
    feedback.textContent = "请每行输入一个 wss:// 地址。地址不能包含账号、密码、查询参数或片段，最多 32 个节点。";
    return;
  }
  nodeButton.disabled = true;
  nodeAddress.readOnly = true;
  feedback.textContent = addresses.length > 1 ? "正在通过匿名登录检查所选节点…" : "";
  try {
    const endpoint = new URL(await selectEndpoint(addresses));
    CONFIG.signalingUrl = endpoint.href;
    // Older CrossDesk servers use the signaling host's default STUN port.
    CONFIG.iceServers = [{ urls: ["stun:" + endpoint.hostname + ":3478"] }];
    nodeAddress.value = endpoint.href;
    nodeButton.textContent = "更换服务器";
    feedback.textContent = "";
    document.getElementById("credentials-panel").hidden = false;
    connectSignaling(false);
  } catch {
    nodeAddress.readOnly = false;
    feedback.textContent = "所选节点均未完成 CrossDesk 登录，请检查地址、证书和网络后重试。";
  } finally {
    nodeButton.disabled = false;
  }
});
