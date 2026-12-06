const MAX_SIDE = 1280;

export function selectDisplay() {
  return navigator.mediaDevices.getDisplayMedia({
    audio: false,
    video: { frameRate: { ideal: 8, max: 10 } },
    selfBrowserSurface: 'exclude',
    surfaceSwitching: 'exclude',
  });
}

export class DisplayCapture {
  #video;
  #canvas;
  #context;

  constructor(video) {
    this.#video = video;
    this.#canvas = document.createElement('canvas');
    this.#context = this.#canvas.getContext('2d', { alpha: false });
  }

  async prepare(stream) {
    if (!this.#context) throw new Error('浏览器无法编码共享画面。');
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

  size() {
    const { videoWidth, videoHeight } = this.#video;
    if (!videoWidth || !videoHeight) return { width: 0, height: 0 };
    const scale = Math.min(1, MAX_SIDE / Math.max(videoWidth, videoHeight));
    return {
      width: Math.max(1, Math.round(videoWidth * scale)),
      height: Math.max(1, Math.round(videoHeight * scale)),
    };
  }

  async jpeg() {
    if (this.#video.readyState < 2) return undefined;
    const { width, height } = this.size();
    if (!width || !height) return undefined;
    if (this.#canvas.width !== width || this.#canvas.height !== height) {
      this.#canvas.width = width;
      this.#canvas.height = height;
    }
    this.#context.drawImage(this.#video, 0, 0, width, height);
    const blob = await new Promise(resolve => this.#canvas.toBlob(resolve, 'image/jpeg', 0.66));
    if (!blob || blob.type !== 'image/jpeg') throw new Error('JPEG 编码失败。');
    return { width, height, bytes: new Uint8Array(await blob.arrayBuffer()) };
  }
}
