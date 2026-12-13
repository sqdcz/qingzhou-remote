export const presets = [
  { quality: 0, maxEdge: 1280, bitrate: 2000, fps: 15 },
  { quality: 1, maxEdge: 1920, bitrate: 6000, fps: 30 },
  { quality: 2, maxEdge: 2560, bitrate: 12000, fps: 30 },
];

export function qualityForBitrate(bitrate) {
  return bitrate <= 2000 ? 0 : bitrate <= 6000 ? 1 : 2;
}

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
  form.innerHTML = `<fieldset><legend>一键应用</legend>
    <button type="button" name="light">低负载 · 720p / 15 fps</button>
    <button type="button" name="balanced">均衡 · 1080p / 30 fps</button></fieldset>
    <label>分辨率上限<select name="resolution" aria-label="分辨率上限">
    <option value="1280">720p · 1280 px</option><option value="1920">1080p · 1920 px</option>
    <option value="2560">1440p · 2560 px</option><option value="3840">4K · 3840 px</option>
    <option value="7680">8K · 7680 px</option><option value="custom">自定义</option></select></label>
    <label>最长边（像素）<input name="maxEdge" type="number" min="640" max="7680" required></label>
    <label>目标码率<select name="rate" aria-label="目标码率">
      ${[1, 2, 4, 6, 8, 12, 20, 50].map(rate => '<option value="' + rate + '">' + rate + ' Mbps</option>').join('')}
      <option value="custom">自定义</option></select></label>
    <label>码率滑块<input name="slider" type="range" min="0.5" max="100" step="0.001"></label>
    <label>自定义码率（Mbps）<input name="mbps" type="number" min="0.5" max="100" step="0.001" required></label>
    <label>目标帧率（fps）<input name="fps" type="number" min="10" max="60" required></label>
    <button type="submit">应用画质</button><output aria-live="polite"></output>`;
  container.append(form);
  const summary = container.querySelector('summary');
  const title = summary.textContent;
  const { resolution, maxEdge, rate, mbps, slider, fps } = form.elements;
  const output = form.querySelector('output');

  function toggle(select, input) {
    input.disabled = input.parentElement.hidden = select.value !== 'custom';
    if (input.disabled) input.value = select.value;
    if (input === mbps) {
      slider.disabled = slider.parentElement.hidden = input.disabled;
      slider.value = mbps.value;
    }
  }
  for (const [select, input] of [[resolution, maxEdge], [rate, mbps]]) {
    select.addEventListener('change', () => toggle(select, input));
  }
  slider.addEventListener('input', () => { mbps.value = slider.value; });
  mbps.addEventListener('input', () => { if (mbps.validity.valid) slider.value = mbps.value; });
  function show(settings) {
    for (const [select, input, value] of [[resolution, maxEdge, settings.maxEdge], [rate, mbps, settings.bitrate / 1000]]) {
      select.value = [...select.options].some(o => o.value === String(value)) ? String(value) : 'custom';
      input.value = value;
      toggle(select, input);
    }
    fps.value = settings.fps;
    summary.textContent = title + ' · 最长边 ' + settings.maxEdge + ' px · ' + settings.bitrate / 1000 + ' Mbps · ' + settings.fps + ' fps';
    output.textContent = '';
  }
  show(presets[1]);
  function applyNow(settings) {
    const message = apply(settings);
    show(settings);
    output.textContent = message;
  }
  form.elements.light.addEventListener('click', () => applyNow({ ...presets[0], custom: true }));
  form.elements.balanced.addEventListener('click', () => applyNow({ ...presets[1], custom: true }));
  form.addEventListener('submit', event => {
    event.preventDefault();
    const bitrate = Math.round(mbps.valueAsNumber * 1000);
    const settings = { quality: qualityForBitrate(bitrate),
      fps: fps.valueAsNumber, maxEdge: maxEdge.valueAsNumber, bitrate, custom: true };
    applyNow(settings);
  });
  return show;
}
