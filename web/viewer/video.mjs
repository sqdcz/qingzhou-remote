const MAX_SIDE = 8192;
const MAX_PIXELS = 33_554_432;
const MAX_QUEUE_BYTES = 64 * 1024 * 1024;
const MAX_QUEUED = 32;

export function readVideo(reader) {
  const seq = reader.u32();
  const x = reader.u32();
  const y = reader.u32();
  const width = reader.u32();
  const height = reader.u32();
  const screenWidth = reader.u32();
  const screenHeight = reader.u32();
  const data = reader.vector();
  const key = reader.bool();
  reader.end();
  const full = x === 0 && y === 0 && width === screenWidth && height === screenHeight;
  if (!width || !height || screenWidth > MAX_SIDE || screenHeight > MAX_SIDE ||
      screenWidth * screenHeight > MAX_PIXELS || x + width > screenWidth || y + height > screenHeight ||
      (key && (x !== 0 || y !== 0)) || data[0] !== 0xff || data[1] !== 0xd8) {
    throw new Error('远端画面格式无效。');
  }
  return { seq, x, y, width, height, screenWidth, screenHeight, data, full, key };
}

export class JpegScreen {
  #canvas;
  #context;
  #queue = [];
  #queuedBytes = 0;
  #busy = false;
  #closed = false;
  #previous;
  #tiles;
  #revision = 0;
  #requested = 0;
  received = 0;
  drawn = 0;
  #onFrame;
  #onKeyframe;
  #needsRefresh = false;
  #visibility = () => {
    if (this.#canvas.ownerDocument?.hidden || this.#closed) return;
    if (this.#needsRefresh) this.#request();
    if (!this.#busy && this.#queue.length) void this.#draw();
  };

  #paused() {
    return this.drawn > 0 && this.#canvas.ownerDocument?.hidden;
  }

  constructor(canvas, onFrame, onKeyframe) {
    this.#canvas = canvas;
    this.#context = canvas.getContext('2d', { alpha: false });
    if (!this.#context) throw new Error('浏览器无法绘制远端画面。');
    this.#onFrame = onFrame;
    this.#onKeyframe = onKeyframe;
    canvas.ownerDocument?.addEventListener('visibilitychange', this.#visibility);
  }

  receive(reader) {
    const next = readVideo(reader);
    const expected = this.#previous && ((this.#previous.seq + 1) >>> 0);
    const sameSize = this.#previous && next.screenWidth === this.#previous.screenWidth &&
      next.screenHeight === this.#previous.screenHeight;
    const refresh = next.full || next.key;
    if (!refresh && (!sameSize || next.seq !== expected)) {
      if (this.#previous) this.#resetQueue();
      this.#request();
      return;
    }
    if (refresh) {
      this.#needsRefresh = false;
      this.#resetQueue(false);
      if (!next.full) this.#tiles = { x: 0, y: 0, height: next.height };
    } else if (this.#queue.length >= MAX_QUEUED || this.#queuedBytes + next.data.length > MAX_QUEUE_BYTES) {
      this.#resetQueue();
      this.#request();
      return;
    }
    if (this.#tiles) {
      const tile = this.#tiles;
      if (tile.x !== next.x || tile.y !== next.y || (tile.x !== 0 && tile.height !== next.height)) {
        this.#resetQueue();
        this.#request();
        return;
      }
      tile.height = next.height;
      tile.x += next.width;
      if (tile.x === next.screenWidth) {
        tile.x = 0;
        tile.y += next.height;
      }
      if (tile.y === next.screenHeight) this.#tiles = undefined;
    }
    next.complete = !this.#tiles;
    next.ordinal = ++this.received;
    this.#previous = { seq: next.seq, screenWidth: next.screenWidth, screenHeight: next.screenHeight };
    this.#queue.push(next);
    this.#queuedBytes += next.data.length;
    if (!this.#busy && !this.#paused()) void this.#draw();
  }

  #resetQueue(invalidate = true) {
    this.#queue = [];
    this.#queuedBytes = 0;
    this.#previous = undefined;
    this.#tiles = undefined;
    if (invalidate) this.#revision++;
  }

  #request() {
    if (this.#paused()) {
      this.#needsRefresh = true;
      return;
    }
    const deferred = this.#needsRefresh;
    this.#needsRefresh = false;
    if (!deferred && Date.now() - this.#requested < 500) return;
    this.#requested = Date.now();
    this.#onKeyframe();
  }

  async #draw() {
    this.#busy = true;
    try {
      while (this.#queue.length && !this.#closed && !this.#paused()) {
        const next = this.#queue.shift();
        const revision = this.#revision;
        this.#queuedBytes -= next.data.length;
        let image;
        try {
          image = await createImageBitmap(new Blob([next.data], { type: 'image/jpeg' }));
          if (this.#closed || revision !== this.#revision) continue;
          if (image.width !== next.width || image.height !== next.height) {
            throw new Error('JPEG 尺寸不匹配');
          }
          if ((next.full || next.key) && (this.#canvas.width !== next.screenWidth || this.#canvas.height !== next.screenHeight)) {
            this.#canvas.width = next.screenWidth;
            this.#canvas.height = next.screenHeight;
          }
          this.#context.drawImage(image, next.x, next.y);
          if (next.complete) {
            this.drawn = next.ordinal;
            this.#onFrame(next.screenWidth, next.screenHeight);
          }
        } catch {
          if (!this.#closed && revision === this.#revision) {
            this.#resetQueue();
            this.#request();
          }
        } finally {
          image?.close();
        }
      }
    } finally {
      this.#busy = false;
    }
  }

  close() {
    this.#closed = true;
    this.#canvas.ownerDocument?.removeEventListener('visibilitychange', this.#visibility);
    this.#resetQueue();
    this.#canvas.width = 1;
    this.#canvas.height = 1;
  }
}
