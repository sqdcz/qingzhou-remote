import { presets } from '../viewer/quality.mjs';

export function selectDisplay() {
  return navigator.mediaDevices.getDisplayMedia({
    audio: false,
    video: { frameRate: { ideal: 60 }, cursor: 'always' },
    selfBrowserSurface: 'exclude',
    surfaceSwitching: 'exclude',
  });
}

export class DisplayCapture {
  #video;
  #canvas;
  #context;
  #lastFrame;
  #lastEncode = 0;

  constructor(video) {
    this.#video = video;
    this.#canvas = document.createElement('canvas');
    this.#context = this.#canvas.getContext('2d', { alpha: false });
  }

  async prepare(stream) {
    if (!this.#context) throw new Error('浏览器无法编码共享画面。');
    this.#lastFrame = undefined;
    this.#video.srcObject = stream;
    await this.#video.play();
    if (!this.size().width) throw new Error('共享画面不可用。');
  }

  release(stream) {
    if (this.#video.srcObject !== stream) return;
    this.#video.srcObject = null;
    this.#canvas.width = 1;
    this.#canvas.height = 1;
  }

  size(settings = presets[1]) {
    const { videoWidth, videoHeight } = this.#video;
    if (!videoWidth || !videoHeight) return { width: 0, height: 0 };
    const scale = Math.min(1, settings.maxEdge / Math.max(videoWidth, videoHeight),
      Math.sqrt((7680 * 4320) / (videoWidth * videoHeight)));
    return {
      width: Math.max(1, Math.round(videoWidth * scale)),
      height: Math.max(1, Math.round(videoHeight * scale)),
    };
  }

  async jpeg(settings = presets[1], force = false) {
    if (this.#video.readyState < 2) return undefined;
    const { width, height } = this.size(settings);
    if (!width || !height) return undefined;
    if (this.#canvas.width !== width || this.#canvas.height !== height) {
      this.#canvas.width = width;
      this.#canvas.height = height;
    }
    // Poll the source counter at the paced send rate. Periodically refresh even
    // when a background tab or browser reports a stalled frame counter.
    const frame = this.#video.getVideoPlaybackQuality?.().totalVideoFrames;
    const now = performance.now();
    if (!force && frame > 0 && frame === this.#lastFrame && now - this.#lastEncode < 1000) return;
    this.#lastFrame = frame;
    this.#lastEncode = now;
    this.#context.drawImage(this.#video, 0, 0, width, height);
    const encode = quality => new Promise(resolve => this.#canvas.toBlob(resolve, 'image/jpeg', quality));
    let blob = await encode([0.50, 0.72, 0.86][settings.quality]);
    if (blob?.size > 15 * 1024 * 1024) blob = await encode(0.3);
    if (!blob || blob.type !== 'image/jpeg') throw new Error('JPEG 编码失败。');
    return { width, height, bytes: new Uint8Array(await blob.arrayBuffer()) };
  }
}
