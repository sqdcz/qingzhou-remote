import { FrameStream, JPEG, Kind, Reader, WEB, Writer, frame, sessionSecrets, trimPassword } from '../viewer/protocol.mjs';

import { presets, qualityForBitrate } from '../viewer/quality.mjs';

const INCOMING = 7;
const ANSWER = 8;
const HOST_NAME = '轻舟网页共享';
const CONSENT_TIMEOUT = 50_000;
const CONNECT_TIMEOUT = 20_000;
const MAX_BUFFER_BYTES = 256 * 1024;
const MAX_JPEG_BYTES = 15 * 1024 * 1024;
const clamp = (value, min, max) => Math.max(min, Math.min(max, value));

function credentials() {
  const number = new Uint32Array(1);
  do crypto.getRandomValues(number); while (number[0] >= 3_600_000_000);
  const id = String(100_000_000 + number[0] % 900_000_000);
  return { id, password: newPassword() };
}

function newPassword() {
  return Array.from(crypto.getRandomValues(new Uint8Array(12)),
    byte => byte.toString(16).padStart(2, '0')).join('');
}

function matchesDigest(supplied, expected) {
  let difference = 0;
  for (let i = 0; i < expected.length; i++) difference |= supplied[i] ^ expected[i];
  return difference === 0;
}

function stopTracks(stream) {
  for (const track of stream.getTracks()) track.stop();
}

export class HostSession {
  #signal;
  #relay;
  #heartbeat;
  #loginTimer;
  #request;
  #choosing = false;
  #state = 'offline';
  #localQuality = presets[1];
  #id;
  #password;

  constructor({ address, selectDisplay, capture, changed, sent, qualityChanged, Socket = WebSocket }) {
    this.address = address;
    this.selectDisplay = selectDisplay;
    this.capture = capture;
    this.changed = changed;
    this.sent = sent;
    this.qualityChanged = qualityChanged;
    this.Socket = Socket;
  }

  setQuality(settings) {
    this.#localQuality = settings;
    if (this.#request) this.#applyQuality(this.#request, settings);
  }

  #applyQuality(request, settings) {
    request.settings = settings;
    request.refresh = true;
    this.qualityChanged?.(settings);
    if (request.frameTimer) {
      clearTimeout(request.frameTimer);
      request.frameTimer = setTimeout(() => void this.#sendVideo(request), 0);
    }
  }

  start() {
    if (this.#state !== 'offline') return;
    const { id, password } = credentials();
    this.#id = id;
    this.#password = password;
    this.#show('opening', '正在连接本站信令服务…');
    try {
      this.#signal = this.#open(this.address.signal, '信令', () => {
        this.#send(this.#signal, Kind.Hello, new Writer().string(id).string(HOST_NAME)
          .u32(WEB).string('web-host/1').finish());
      }, (kind, reader) => this.#onSignal(kind, reader), message => this.stop(message));
      this.#loginTimer = setTimeout(() => this.stop('信令连接超时，请重试。'), CONNECT_TIMEOUT);
    } catch {
      this.stop('无法连接本站信令服务。');
    }
  }

  async choose() {
    const request = this.#request;
    if (this.#state !== 'pending' || this.#choosing) return;
    this.#choosing = true;
    this.#show('choosing', '请在浏览器选择框中选择要共享的内容。');
    try {
      // Invoke the picker before yielding so the browser sees the local click activation.
      const stream = await this.selectDisplay();
      if (this.#request !== request) {
        stopTracks(stream);
        return;
      }
      request.stream = stream;
      const track = stream.getVideoTracks()[0];
      if (!track || track.readyState !== 'live') throw new Error('没有可用的画面。');
      request.track = track;
      track.addEventListener('ended', () => {
        if (this.#request === request) this.endShare('浏览器已停止屏幕共享。');
      }, { once: true });
      await this.capture.prepare(stream);
      if (this.#request === request && track.readyState === 'live') {
        this.#show('preview', '确认下方是本次要发送给对方的画面。');
      }
    } catch {
      if (this.#request === request) this.endShare('画面选择已取消或浏览器无法采集。');
    } finally {
      this.#choosing = false;
      this.#show(this.#state);
    }
  }

  async accept() {
    const request = this.#request;
    if (this.#state !== 'preview' || this.#choosing || request.track.readyState !== 'live') return;
    this.#show('authorizing', '正在准备本次共享…');
    this.#arm(request, CONNECT_TIMEOUT, '连接超时，已停止共享。');
    const password = this.#password;
    do this.#password = newPassword(); while (this.#password === password);
    try {
      const { digest, cipher } = await sessionSecrets(request.id, password, false);
      if (this.#request !== request) {
        cipher.clear();
        digest.fill(0);
        return;
      }
      if (request.track.readyState !== 'live') {
        cipher.clear();
        digest.fill(0);
        this.endShare('画面采集已结束。');
        return;
      }
      request.cipher = cipher;
      request.digest = digest;
      this.#answer(request.id, true, '', true);
      request.accepted = true;
      this.#show('grant', '已同意本次共享，正在等待中继…');
    } catch {
      if (this.#request === request) this.endShare('无法建立加密会话，已停止共享。');
    }
  }

  endShare(message = '本次共享已停止。') {
    const request = this.#request;
    if (!request) return;
    this.#release(request, message);
    this.#show('idle', message);
  }

  stop(message = '已下线。') {
    if (this.#state === 'offline') return;
    if (this.#request) this.#release(this.#request, '共享者已下线。');
    clearInterval(this.#heartbeat);
    clearTimeout(this.#loginTimer);
    const signal = this.#signal;
    this.#signal = undefined;
    signal?.close();
    this.#id = undefined;
    this.#password = undefined;
    this.#show('offline', message);
  }

  #message = '';

  #show(state, message = this.#message) {
    this.#state = state;
    this.#message = message;
    this.changed({
      state, message, choosing: this.#choosing, id: this.#id, password: this.#password,
      peer: this.#request?.peer,
    });
  }

  #arm(request, delay, message) {
    clearTimeout(request.timeout);
    request.timeout = setTimeout(() => {
      if (this.#request === request) this.endShare(message);
    }, delay);
  }

  #release(request, reason) {
    this.#request = undefined;
    this.qualityChanged?.(this.#localQuality);
    clearTimeout(request.timeout);
    clearTimeout(request.frameTimer);
    if (request.stream) {
      stopTracks(request.stream);
      this.capture.release(request.stream);
    }
    request.digest?.fill(0);
    request.cipher?.clear();
    const relay = this.#relay;
    this.#relay = undefined;
    try {
      if (relay?.readyState === this.Socket.OPEN) this.#send(relay, Kind.Bye);
      if (!request.accepted && this.#signal?.readyState === this.Socket.OPEN) {
        this.#answer(request.id, false, reason, true);
      }
    } catch {
      // Socket closure is also sufficient to abandon the request.
    } finally {
      relay?.close();
    }
  }

  #open(url, label, opened, receive, failure) {
    const socket = new this.Socket(url);
    const stream = new FrameStream();
    socket.binaryType = 'arraybuffer';
    const current = () => socket === this.#signal || socket === this.#relay;
    const listen = handler => event => {
      if (!current()) return;
      try {
        handler(event);
      } catch {
        failure(label + '协议或连接异常，已停止共享。');
      }
    };
    socket.addEventListener('open', listen(opened));
    socket.addEventListener('message', listen(({ data }) => {
      if (!(data instanceof ArrayBuffer)) throw new Error('无效数据');
      stream.push(new Uint8Array(data), (kind, payload) => {
        if (current()) receive(kind, new Reader(payload), payload);
      });
    }));
    socket.addEventListener('error', listen(() => failure(label + '连接失败。')));
    socket.addEventListener('close', listen(() => failure(label + '连接已关闭。')));
    return socket;
  }

  #send(socket, kind, payload) {
    if (socket?.readyState !== this.Socket.OPEN) throw new Error('连接已关闭');
    socket.send(frame(kind, payload));
  }

  #answer(session, accepted, reason, passwordOk) {
    this.#send(this.#signal, ANSWER, new Writer().u64(session).bool(accepted)
      .string(reason).bool(passwordOk).finish());
  }

  #onSignal(kind, reader) {
    if (kind === Kind.Bye) {
      this.stop('信令服务器已断开连接。');
    } else if (kind === Kind.HelloAck && this.#state === 'opening') {
      const ok = reader.bool();
      const reason = reader.string();
      if (!ok) {
        this.stop(reason || '服务器拒绝注册，请重试。');
        return;
      }
      clearTimeout(this.#loginTimer);
      this.#heartbeat = setInterval(() => {
        try {
          this.#send(this.#signal, Kind.Heartbeat);
        } catch {
          this.stop('信令连接已关闭。');
        }
      }, 1000);
      this.#show('idle', '已上线，等待对方请求。');
    } else if (kind === INCOMING && this.#state !== 'opening') {
      this.#incoming(reader);
    } else if (kind === Kind.RelayGrant && this.#state === 'grant') {
      this.#join(reader);
    }
  }

  #incoming(reader) {
    const id = reader.u64();
    const from = reader.string();
    const name = reader.string();
    reader.u32(); // Platform.
    reader.bool(); // Local consent is required regardless of the viewer's preference.
    if (reader.bool()) reader.string(); // Public address. Web hosts only use the relay.
    const offered = trimPassword(reader.string());
    reader.end();
    if (this.#request?.id === id) return;
    if (!id || !/^[0-9]{6,32}$/.test(from) || offered !== this.#password) {
      this.#answer(id, false, '连接资料或临时密码不正确。', false);
      return;
    }
    if (this.#state !== 'idle' || this.#choosing) {
      this.#answer(id, false, '网页共享端正在处理另一项请求。', true);
      return;
    }
    const peer = name.replace(/[\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/gu, '').trim().slice(0, 64);
    const request = { id, peer: peer ? peer + '（' + from + '）' : from, seq: 0, settings: this.#localQuality };
    this.#request = request;
    this.#arm(request, CONSENT_TIMEOUT, '确认超时，已拒绝本次请求。');
    this.#show('pending', '收到观看请求，请在本页选择允许或拒绝。');
  }

  #join(reader) {
    const request = this.#request;
    if (reader.u64() !== request.id) return;
    const ok = reader.bool();
    const reason = reader.string();
    if (!ok) {
      this.endShare(reason || '中继申请失败。');
      return;
    }
    reader.string(); // Native relay address; use the same-origin WebSocket route.
    const token = reader.string();
    if (!token || !reader.bool()) throw new Error('中继角色不符');
    reader.end();
    this.#show('pairing', '正在等待对方加入中继…');
    this.#relay = this.#open(this.address.relay, '中继', () => {
      this.#send(this.#relay, Kind.RelayAuth, new Writer().u64(request.id).string(token).bool(false).finish());
    }, (kind, relayReader, payload) => this.#onRelay(request, kind, relayReader, payload),
    message => this.endShare(message));
  }

  #onRelay(request, kind, reader, payload) {
    if (kind === Kind.Bye) {
      this.endShare('对方已断开连接。');
    } else if (kind === Kind.RelayAuth && this.#state === 'pairing') {
      const ok = reader.bool();
      const reason = reader.string();
      const waiting = reader.bool();
      reader.end();
      if (!ok) this.endShare(reason || '中继认证失败。');
      else if (!waiting) this.#show('auth', '正在验证观看方…');
    } else if (kind === Kind.Auth && this.#state === 'auth') {
      this.#authenticate(request, reader);
    } else if (kind === Kind.Control && this.#state === 'streaming') {
      this.#control(request, new Reader(request.cipher.decrypt(payload)));
    }
  }

  #authenticate(request, reader) {
    const session = reader.u64();
    const digest = reader.bytes(32);
    reader.string(); // Viewer's display name was supplied by signaling.
    reader.u32();
    const codecs = reader.u8();
    reader.end();
    const { width, height } = this.capture.size(request.settings);
    const ok = session === request.id && matchesDigest(digest, request.digest) &&
      (codecs & JPEG) !== 0 && width > 0 && height > 0 && request.track.readyState === 'live';
    request.digest.fill(0);
    request.digest = undefined;
    const reason = ok ? '' : '会话认证失败或观看端不支持 JPEG。';
    this.#send(this.#relay, Kind.AuthAck, new Writer().bool(ok).string(reason)
      .u32(ok ? width : 0).u32(ok ? height : 0).u8(JPEG).finish());
    if (!ok) {
      this.endShare(reason);
      return;
    }
    clearTimeout(request.timeout);
    this.#show('streaming', '正在向对方共享所选画面。');
    if (request.track.getSettings?.().cursor === 'always') {
      this.#send(this.#relay, Kind.Control, request.cipher.encrypt(new Writer().u32(10).finish()));
    }
    void this.#sendVideo(request);
  }

  #control(request, reader) {
    const command = reader.u32();
    if (command === 0) {
      reader.end();
      request.refresh = true;
    } else if (command === 2) {
      reader.end();
      this.endShare('对方已断开连接。');
    } else if (command === 3) {
      const stamp = reader.u64();
      reader.end();
      if (this.#relay.bufferedAmount < MAX_BUFFER_BYTES) {
        this.#send(this.#relay, Kind.Control, request.cipher.encrypt(new Writer().u32(4).u64(stamp).finish()));
      }
    } else if (command === 1 || command === 8) {
      const preset = presets[Math.min(2, reader.u8())];
      const fps = command === 8 ? clamp(reader.u8(), 10, 60) : request.settings.fps;
      reader.end();
      this.#applyQuality(request, { ...preset, fps });
    } else if (command === 9) {
      const maxEdge = clamp(reader.u16(), 640, 7680);
      const bitrate = clamp(reader.u32(), 500, 100000);
      const fps = clamp(reader.u8(), 10, 60);
      reader.end();
      this.#applyQuality(request, { quality: qualityForBitrate(bitrate), maxEdge, bitrate, fps });
    }
  }

  async #sendVideo(request) {
    const relay = this.#relay;
    if (this.#request !== request) return;
    request.frameTimer = undefined;
    const started = performance.now();
    let bytesSent = 0;
    if (request.track.readyState !== 'live') {
      this.endShare('画面采集已结束。');
      return;
    }
    try {
      const settings = request.settings;
      // Limit queued video to about 100 ms at the requested bitrate.
      const limit = Math.min(MAX_BUFFER_BYTES, settings.bitrate * 100 / 8);
      if (!request.track.muted && relay.readyState === this.Socket.OPEN && relay.bufferedAmount < limit) {
        request.retryDelay = 0;
        const force = request.refresh;
        request.refresh = false;
        const image = await this.capture.jpeg(settings, force);
        if (this.#request !== request) return;
        if (image && image.bytes.length <= MAX_JPEG_BYTES && !request.track.muted &&
            request.track.readyState === 'live' && relay.bufferedAmount < limit && settings === request.settings) {
          request.seq = (request.seq + 1) >>> 0;
          const { width, height, bytes } = image;
          const payload = new Writer().u32(request.seq).u32(0).u32(0)
            .u32(width).u32(height).u32(width).u32(height).u64(bytes.length).bytes(bytes).bool(true).finish();
          this.#send(relay, Kind.Video, request.cipher.encrypt(payload));
          bytesSent = payload.length + 29;
          this.sent?.(bytesSent, width, height);
        } else if (image) {
          request.refresh = true;
        }
      } else {
        request.retryDelay = Math.min(250, (request.retryDelay || 20) * 2);
      }
      const { fps, bitrate } = request.settings;
      const interval = Math.max(request.retryDelay, 1000 / fps, bytesSent * 8 / bitrate);
      request.frameTimer = setTimeout(() => void this.#sendVideo(request), Math.max(0, interval - (performance.now() - started)));
    } catch {
      if (this.#request === request) this.endShare('画面编码或发送失败，已停止共享。');
    }
  }
}
