import {
  FrameStream, JPEG, Kind, Reader, WEB, Writer, frame, sessionSecrets, trimPassword,
} from './protocol.mjs';

const VIEWER_NAME = '轻舟网页主控';
const DESKTOPS = new Set([0, 2]);
const MAX_SEND_BUFFER = 64 * 1024;
const STATES = {
  opening: '正在连接信令服务器…',
  lookup: '正在查找设备…',
  consent: '等待远端设备确认本次连接…',
  grant: '正在申请中继…',
  pairing: '正在等待远端加入中继…',
  auth: '正在验证远端会话密码…',
  streaming: '已通过认证，正在等待远端画面…',
};

function readCursor(reader) {
  const seq = reader.u64();
  const x = reader.u32(), y = reader.u32();
  const sourceWidth = reader.u32(), sourceHeight = reader.u32();
  const visible = reader.bool(), buttons = reader.u8();
  if (!sourceWidth || !sourceHeight || (visible && (x >= sourceWidth || y >= sourceHeight)) || buttons > 7) {
    throw new Error('远端指针状态无效');
  }
  let shape;
  if (reader.bool()) {
    const width = reader.u16(), height = reader.u16(), hotX = reader.u16(), hotY = reader.u16();
    const pixels = reader.vector();
    if (width > 128 || height > 128 || hotX >= width || hotY >= height || pixels.length !== width * height * 4) {
      throw new Error('远端指针图像无效');
    }
    shape = { width, height, hotX, hotY, pixels };
  }
  reader.end();
  return { seq, x, y, sourceWidth, sourceHeight, visible, buttons, shape };
}

export function endpoints(location) {
  const local = ['localhost', '127.0.0.1', '[::1]'].includes(location.hostname);
  if (location.protocol !== 'https:' && !(location.protocol === 'http:' && local)) {
    throw new Error('请通过 HTTPS 打开轻舟网页主控。');
  }
  const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:';
  return { signal: scheme + '//' + location.host + '/ws', relay: scheme + '//' + location.host + '/relay-ws' };
}

function randomDeviceId() {
  const word = new Uint32Array(1);
  do crypto.getRandomValues(word); while (word[0] >= 4_000_000_000);
  return String(word[0] % 1_000_000_000).padStart(9, '0');
}

export class ViewerSession {
  #stage;
  #status;
  #signal;
  #relay;
  #timeout;
  #heartbeat;
  #incomingFrame = false;
  #cipher;
  #digest;
  #device;
  #password;
  #session;
  #address;
  #viewerId;
  inputScreen;
  #platform;

  constructor({ device, password, address, status, video, ended, cursorFeedback }) {
    this.#device = device;
    this.#password = trimPassword(password);
    this.#address = address;
    this.#status = status;
    this.video = video;
    this.cursorFeedback = cursorFeedback;
    this.ended = ended;
  }

  async start() {
    this.#advance('opening');
    do this.#viewerId = randomDeviceId(); while (this.#viewerId === this.#device);
    const random = new BigUint64Array(1);
    do crypto.getRandomValues(random); while (random[0] === 0n);
    this.#session = random[0];
    try {
      const { digest, cipher } = await sessionSecrets(this.#session, this.#password);
      if (this.#stage === 'closed') {
        cipher.clear();
        digest.fill(0);
        return;
      }
      this.#digest = digest;
      this.#cipher = cipher;
      this.#signal = this.#open(this.#address.signal, this.#onSignal, () => {
        this.#send(this.#signal, Kind.Hello, new Writer().string(this.#viewerId)
          .string(VIEWER_NAME).u32(WEB).string('web-viewer/1').finish());
      }, '信令');
    } catch (error) {
      this.#finish(error.message, true);
    }
  }

  #advance(stage, timeout = 15_000) {
    clearTimeout(this.#timeout);
    this.#stage = stage;
    this.#status(STATES[stage]);
    const failure = stage === 'consent' ? '等待远端确认超时，请重新请求连接。' : '连接超时，请重试。';
    this.#timeout = setTimeout(() => this.#finish(failure, true), timeout);
  }

  #open(url, receive, opened, label) {
    const socket = new WebSocket(url);
    const stream = new FrameStream();
    socket.binaryType = 'arraybuffer';
    const handle = callback => value => {
      if (this.#stage === 'closed') return;
      try {
        callback(value);
      } catch (error) {
        this.#finish(error.message, true);
      }
    };
    socket.addEventListener('open', handle(opened));
    socket.addEventListener('message', handle(({ data }) => {
      if (!(data instanceof ArrayBuffer)) throw new Error(label + '返回了无效的数据。');
      stream.push(new Uint8Array(data), (kind, payload) => {
        if (this.#stage !== 'closed') receive.call(this, kind, new Reader(payload), payload);
      });
    }));
    socket.addEventListener('close', handle(() => this.#finish(label + '连接已关闭。', true)));
    socket.addEventListener('error', handle(() => this.#finish('无法连接' + label + '服务。', true)));
    return socket;
  }

  #send(socket, kind, payload) { socket.send(frame(kind, payload)); }

  #onSignal(kind, reader) {
    if (kind === Kind.Bye) {
      this.#finish('信令服务器已结束连接。', true);
    } else if (kind === Kind.HelloAck && this.#stage === 'opening') {
      const ok = reader.bool();
      const reason = reader.string();
      if (!ok) throw new Error(reason || '信令服务器拒绝登录。');
      this.#heartbeat = setInterval(() => {
        if (this.#signal?.readyState === WebSocket.OPEN) this.#send(this.#signal, Kind.Heartbeat);
      }, 1000);
      this.#advance('lookup');
      this.#send(this.#signal, Kind.Query, new Writer().string(this.#device).finish());
    } else if (kind === Kind.QueryAck && this.#stage === 'lookup') {
      if (reader.string() !== this.#device) return;
      const online = reader.bool();
      reader.string();
      const platform = reader.u32();
      if (!online) throw new Error('远端设备未在线。');
      if (!DESKTOPS.has(platform) && platform !== WEB) throw new Error('请选择 Windows、Linux 或已开启共享的浏览器设备。');
      this.#platform = platform;
      this.#advance('consent', 60_000);
      const request = new Writer().u64(this.#session).string(this.#device)
        .string(VIEWER_NAME).u32(WEB).bool(true).string(this.#password).finish();
      this.#password = '';
      this.#send(this.#signal, Kind.Connect, request);
      request.fill(0);
    } else if (kind === Kind.AnswerBack && this.#stage === 'consent') {
      if (reader.u64() !== this.#session) return;
      const accepted = reader.bool();
      const reason = reader.string();
      if (!accepted) throw new Error(reason || '远端设备拒绝了本次连接。');
      reader.string();
      if (reader.u32() !== this.#platform) throw new Error('远端设备类型已变更，请重新连接。');
      this.#advance('grant');
      this.#send(this.#signal, Kind.RelayRequest, new Writer().u64(this.#session).string(this.#device).finish());
    } else if (kind === Kind.RelayGrant && this.#stage === 'grant') {
      if (reader.u64() !== this.#session) return;
      const ok = reader.bool();
      const reason = reader.string();
      if (!ok) throw new Error(reason || '服务器拒绝分配中继。');
      reader.string();  // Native relay address. The browser uses the same-origin bridge.
      const token = reader.string();
      if (!token || reader.bool()) throw new Error('中继分配信息无效。');
      reader.end();
      this.#advance('pairing');
      this.#relay = this.#open(this.#address.relay, this.#onRelay, () => {
        this.#send(this.#relay, Kind.RelayAuth, new Writer().u64(this.#session).string(token).bool(true).finish());
      }, '中继');
    }
  }

  #onRelay(kind, reader, payload) {
    if (kind === Kind.Bye) {
      this.#finish('远端设备结束了本次连接。');
    } else if (kind === Kind.RelayAuth && this.#stage === 'pairing') {
      const ok = reader.bool();
      const reason = reader.string();
      const waiting = reader.bool();
      reader.end();
      if (!ok) throw new Error(reason || '中继认证失败。');
      if (waiting) return;
      this.#advance('auth');
      this.#send(this.#relay, Kind.Auth, new Writer().u64(this.#session).bytes(this.#digest)
        .string(VIEWER_NAME).u32(WEB).u8(JPEG).finish());
      this.#digest.fill(0);
      this.#digest = undefined;
    } else if (kind === Kind.AuthAck && this.#stage === 'auth') {
      const ok = reader.bool();
      const reason = reader.string();
      if (!ok) throw new Error(reason || '远端会话认证失败。');
      const width = reader.u32();
      const height = reader.u32();
      const codec = reader.u8();
      reader.end();
      if (!width || !height || codec !== JPEG) throw new Error('远端返回了无效的画面参数。');
      this.inputScreen = { width, height, platform: this.#platform };
      this.#advance('streaming');
      if (this.#platform !== WEB) this.#send(this.#relay, Kind.Control, this.#cipher.encrypt(new Writer().u32(11).finish()));
    } else if (this.#stage === 'streaming' && kind === Kind.Video) {
      this.video(new Reader(this.#cipher.decrypt(payload)), payload.length + 5);
    } else if (this.#stage === 'streaming' && kind === Kind.Control) {
      const control = new Reader(this.#cipher.decrypt(payload));
      const command = control.u32();
      if (command === 2) this.#finish('远端设备结束了本次连接。');
      else if (command === 12) this.cursorFeedback?.(readCursor(control));
    }
  }

  frameReady() {
    if (this.#stage !== 'streaming') return;
    clearTimeout(this.#timeout);
    this.#incomingFrame = true;
  }

  input(payload, discardable = false) {
    if (this.#platform === WEB || !this.#incomingFrame || this.#relay?.readyState !== WebSocket.OPEN) return false;
    if (this.#relay.bufferedAmount > MAX_SEND_BUFFER) {
      if (!discardable) this.#finish('中继连接拥堵，远程控制已断开。', true);
      return false;
    }
    this.#send(this.#relay, Kind.Input, this.#cipher.encrypt(payload));
    return true;
  }

  setQuality({ quality, fps, maxEdge, bitrate, custom }) {
    if (this.#stage !== 'streaming' || this.#relay?.readyState !== WebSocket.OPEN) return false;
    const send = writer => this.#send(this.#relay, Kind.Control, this.#cipher.encrypt(writer.finish()));
    send(new Writer().u32(8).u8(quality).u8(fps));
    if (custom) send(new Writer().u32(9).u16(maxEdge).u32(bitrate).u8(fps));
    return true;
  }

  requestKeyframe() {
    if (this.#stage === 'streaming' && this.#relay?.readyState === WebSocket.OPEN) {
      this.#send(this.#relay, Kind.Control, this.#cipher.encrypt(new Writer().u32(0).finish()));
    }
  }

  stop() {
    if (this.#incomingFrame && this.#relay?.readyState === WebSocket.OPEN) this.#send(this.#relay, Kind.Bye);
    this.#finish('连接已断开。');
  }

  #finish(message, error = false) {
    if (this.#stage === 'closed') return;
    this.#stage = 'closed';
    this.#incomingFrame = false;
    clearTimeout(this.#timeout);
    clearInterval(this.#heartbeat);
    this.#cipher?.clear();
    this.#digest?.fill(0);
    this.#password = '';
    this.#relay?.close();
    this.#signal?.close();
    this.ended(message, error);
  }
}
