// Vendored @noble/ciphers 1.3.0. Module suffixes match the viewer's static routes.
import { chacha20poly1305 } from './vendor/chacha.mjs';

export const Kind = Object.freeze({
  Hello: 1, HelloAck: 2, Heartbeat: 3, Query: 4, QueryAck: 5,
  Connect: 6, AnswerBack: 9, RelayRequest: 11, RelayGrant: 12, RelayAuth: 14,
  Auth: 20, AuthAck: 21, Video: 22, Input: 23, Control: 25, Bye: 26,
});
export const WEB = 5;
export const JPEG = 1;
const MAX_FRAME_LENGTH = 16 * 1024 * 1024;
const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true });

export class Writer {
  #chunks = [];
  #length = 0;

  bytes(value) {
    this.#chunks.push(value);
    this.#length += value.length;
    return this;
  }

  u8(value) { return this.bytes(Uint8Array.of(value)); }
  bool(value) { return this.u8(value ? 1 : 0); }

  u16(value) {
    const bytes = new Uint8Array(2);
    new DataView(bytes.buffer).setUint16(0, value, true);
    return this.bytes(bytes);
  }

  u32(value) {
    const bytes = new Uint8Array(4);
    new DataView(bytes.buffer).setUint32(0, value, true);
    return this.bytes(bytes);
  }

  u64(value) {
    const bytes = new Uint8Array(8);
    new DataView(bytes.buffer).setBigUint64(0, BigInt(value), true);
    return this.bytes(bytes);
  }

  string(value) {
    const bytes = encoder.encode(value);
    return this.u64(bytes.length).bytes(bytes);
  }

  finish() {
    const result = new Uint8Array(this.#length);
    let offset = 0;
    for (const chunk of this.#chunks) {
      result.set(chunk, offset);
      offset += chunk.length;
    }
    return result;
  }
}

export class Reader {
  #data;
  #offset = 0;

  constructor(bytes) { this.#data = bytes; }

  bytes(length) {
    if (length > this.#data.length - this.#offset) throw new Error('协议数据不完整');
    const start = this.#offset;
    this.#offset += length;
    return this.#data.subarray(start, this.#offset);
  }

  u8() { return this.bytes(1)[0]; }

  bool() {
    const value = this.u8();
    if (value > 1) throw new Error('协议字段无效');
    return value === 1;
  }

  u16() {
    const bytes = this.bytes(2);
    return new DataView(bytes.buffer, bytes.byteOffset, 2).getUint16(0, true);
  }

  u32() {
    const bytes = this.bytes(4);
    return new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
  }

  u64() {
    const bytes = this.bytes(8);
    return new DataView(bytes.buffer, bytes.byteOffset, 8).getBigUint64(0, true);
  }

  vector() {
    const length = this.u64();
    if (length > BigInt(this.#data.length - this.#offset)) throw new Error('协议数据不完整');
    return this.bytes(Number(length));
  }

  string() { return decoder.decode(this.vector()); }

  end() {
    if (this.#offset !== this.#data.length) throw new Error('协议帧包含多余数据');
  }
}

export function frame(kind, payload = new Uint8Array()) {
  const bytes = new Uint8Array(5 + payload.length);
  new DataView(bytes.buffer).setUint32(0, payload.length + 1);
  bytes[4] = kind;
  bytes.set(payload, 5);
  return bytes;
}

// TCP reads can be split or joined when the bridge creates WebSocket messages.
export class FrameStream {
  #header = new Uint8Array(4);
  #offset = 0;
  #body = null;

  push(chunk, receive) {
    while (chunk.length) {
      const buffer = this.#body ?? this.#header;
      const count = Math.min(buffer.length - this.#offset, chunk.length);
      buffer.set(chunk.subarray(0, count), this.#offset);
      this.#offset += count;
      chunk = chunk.subarray(count);
      if (this.#offset !== buffer.length) continue;

      this.#offset = 0;
      if (this.#body) {
        this.#body = null;
        receive(buffer[0], buffer.subarray(1));
      } else {
        const length = new DataView(buffer.buffer).getUint32(0);
        if (length < 1 || length > MAX_FRAME_LENGTH) throw new Error('协议帧长度无效');
        // A complete WebSocket payload can be consumed directly. Only allocate
        // a reassembly buffer for frames split across messages.
        if (chunk.length >= length) {
          receive(chunk[0], chunk.subarray(1, length));
          chunk = chunk.subarray(length);
        } else {
          this.#body = new Uint8Array(length);
        }
      }
    }
  }
}

export function trimPassword(password) {
  return password.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
}

async function passwordHash(prefix, session, password) {
  const label = encoder.encode(prefix);
  const secret = encoder.encode(trimPassword(password));
  const bytes = new Uint8Array(label.length + 8 + secret.length);
  bytes.set(label);
  new DataView(bytes.buffer).setBigUint64(label.length, session);
  bytes.set(secret, label.length + 8);
  secret.fill(0);
  try {
    return new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  } finally {
    bytes.fill(0);
  }
}

export async function sessionSecrets(session, password, initiator = true) {
  const [digest, key] = await Promise.all([
    passwordHash('qingzhou-auth-v1', session, password),
    passwordHash('qingzhou-e2ee-v1', session, password),
  ]);
  return { digest, cipher: new SessionCipher(key, initiator) };
}

export class SessionCipher {
  #key;
  #initiator;
  #outgoing = 0n;
  #incoming = 0n;

  constructor(key, initiator = true) { this.#key = key; this.#initiator = initiator; }

  #cipher(sequence, direction) {
    const nonce = new Uint8Array(12);
    const view = new DataView(nonce.buffer);
    view.setBigUint64(0, sequence);
    view.setUint32(8, direction);
    return chacha20poly1305(this.#key, nonce);
  }

  encrypt(payload) {
    const sequence = this.#outgoing++;
    const encrypted = this.#cipher(sequence, this.#initiator ? 0 : 1).encrypt(payload);
    const wire = new Uint8Array(8 + encrypted.length);
    new DataView(wire.buffer).setBigUint64(0, sequence);
    wire.set(encrypted, 8);
    return wire;
  }

  decrypt(wire) {
    if (wire.length < 24) throw new Error('画面密文长度无效');
    const sequence = new DataView(wire.buffer, wire.byteOffset, 8).getBigUint64(0);
    if (sequence < this.#incoming) throw new Error('收到重复或乱序的画面数据');
    let payload;
    try {
      payload = this.#cipher(sequence, this.#initiator ? 1 : 0).decrypt(wire.subarray(8));
    } catch {
      throw new Error('画面数据未通过加密验证');
    }
    this.#incoming = sequence + 1n;
    return payload;
  }

  clear() { this.#key.fill(0); }
}
