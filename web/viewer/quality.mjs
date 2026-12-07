export const presets = [
  { quality: 0, maxEdge: 1280, bitrate: 2000, fps: 15 },
  { quality: 1, maxEdge: 1920, bitrate: 6000, fps: 30 },
  { quality: 2, maxEdge: 2560, bitrate: 12000, fps: 30 },
];

export function videoStats(element, direction) {
  let bytes = 0;
  let frames = 0;
  let previous = 0;
  let timer;
  let dimensions = '';
  return {
    record(count, updates, width, height) {
      bytes += count;
      frames += updates;
      if (width && height) dimensions = width + ' × ' + height + ' · ';
      if (timer) return;
      previous = performance.now();
      timer = setInterval(() => {
        const now = performance.now();
        const elapsed = now - previous;
        element.textContent = dimensions + '实际 ' + (frames * 1000 / elapsed).toFixed(1) + ' fps · ' + direction + ' ' + (bytes * 8 / elapsed / 1000).toFixed(2) + ' Mbps';
        previous = now;
        bytes = frames = 0;
      }, 1000);
    },
    clear() {
      clearInterval(timer);
      timer = undefined;
      bytes = frames = 0;
      dimensions = element.textContent = '';
    },
  };
}

export function qualityForm(container, apply) {
  const form = document.createElement('form');
  form.className = 'quality-form';
  form.innerHTML = `<label>画质<select name="mode" aria-label="画质"><option value="0">流畅</option><option value="1" selected>均衡</option><option value="2">清晰</option><option value="custom">自定义</option></select></label>
    <fieldset hidden><legend>自定义画面</legend>
      <label>分辨率上限<select name="resolution" aria-label="分辨率上限">
        <option value="1280">720p · 1280</option><option value="1920" selected>1080p · 1920</option>
        <option value="2560">1440p · 2560</option><option value="3840">4K · 3840</option>
        <option value="7680">8K · 7680</option><option value="other">指定最长边</option>
      </select></label>
      <label>最长边（像素）<input name="maxEdge" type="number" min="640" max="7680" value="1920" required></label>
      <label>码率滑块<input name="slider" type="range" min="500" max="100000" value="6000" step="1"></label>
      <label>目标码率（kbps）<input name="bitrate" type="number" min="500" max="100000" value="6000" required></label>
      <label>目标帧率（fps）<input name="fps" type="number" min="10" max="60" value="30" required></label>
      <p>分辨率按源画面的最长边等比缩小。4K 和 8K 分别以 3840 和 7680 像素为上限。</p>
    </fieldset><button type="submit">应用画质</button><output aria-live="polite"></output>`;
  container.append(form);
  const { mode, resolution, maxEdge, slider, bitrate, fps } = form.elements;
  resolution.addEventListener('change', () => {
    if (resolution.value === 'other') maxEdge.select();
    else maxEdge.value = resolution.value;
  });
  maxEdge.addEventListener('input', () => {
    resolution.value = [...resolution.options].some(option => option.value === maxEdge.value) ? maxEdge.value : 'other';
  });
  slider.addEventListener('input', () => { bitrate.value = slider.value; });
  bitrate.addEventListener('input', () => { if (bitrate.validity.valid) slider.value = bitrate.value; });
  const fields = form.querySelector('fieldset');
  const output = form.querySelector('output');
  function toggle() {
    fields.disabled = fields.hidden = mode.value !== 'custom';
    output.textContent = '';
  }
  mode.addEventListener('change', toggle);
  toggle();
  form.addEventListener('submit', event => {
    event.preventDefault();
    const custom = mode.value === 'custom';
    const settings = custom ? { quality: 2, maxEdge: maxEdge.valueAsNumber, bitrate: bitrate.valueAsNumber, fps: fps.valueAsNumber, custom } : presets[Number(mode.value)];
    output.textContent = apply(settings);
  });
}
