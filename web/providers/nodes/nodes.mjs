const providers = {
  crossdesk: { name: 'CrossDesk', defaultUrl: 'wss://api.crossdesk.cn:9099', scheme: 'wss:', help: '选择与被控端相同的信令服务器。拖动手柄调整顺序。' },
  osmium: { name: 'Osmium', defaultUrl: 'https://web.osmiumremote.org', scheme: 'https:', help: '在轻舟内打开所选 OsmiumWeb 站点，登录后可查看和控制设备。若只想在系统浏览器查看设备，请从轻舟的账号设备来源页打开服务商账号页。浏览器登录后，设备列表仅在服务商页面显示。' },
};
const id = location.hash.slice(1);
if (!Object.prototype.hasOwnProperty.call(providers, id)) {
  document.querySelector('main').textContent = '请从连接设置中选择 Osmium 或 CrossDesk。';
} else {
  manage(id, providers[id]);
}

function manage(id, provider) {
  const key = 'qingzhou.provider-nodes.v1.' + id;
  const multiple = id === 'crossdesk';
  const get = selector => document.querySelector(selector);
  const list = get('#rows'), address = get('#address'), status = get('#status');
  const parallel = get('#parallel'), section = get('#section'), connect = get('#connect');
  const normalize = value => {
    const url = new URL(value.trim());
    if (url.protocol !== provider.scheme || url.username || url.password || url.search || url.hash) throw Error();
    return url.href;
  };
  let rows = [{ url: normalize(provider.defaultUrl), selected: true }];
  let saved;
  try { saved = JSON.parse(localStorage.getItem(key)); } catch { /* Storage may be disabled. */ }
  if (Array.isArray(saved?.rows)) {
    const restored = [];
    for (const row of saved.rows.slice(0, 32)) {
      try {
        const url = normalize(row.url);
        if (!restored.some(r => r.url === url)) restored.push({ url, selected: row.selected === true });
      } catch { /* Ignore obsolete addresses saved by an earlier version. */ }
    }
    rows = restored;
    if (!multiple && rows.length) {
      const selected = rows.find(r => r.selected) || rows[0];
      rows.forEach(r => { r.selected = r === selected; });
    }
    parallel.checked = saved.parallel === true;
    section.open = saved.open !== false;
  }
  get('#title').textContent = provider.name + (multiple ? ' 信令节点' : ' 服务部署');
  get('#help').textContent = provider.help;
  get('#address-label').textContent = multiple ? '添加 WSS 信令地址' : '添加 HTTPS 服务站点';
  address.placeholder = provider.defaultUrl;
  get('#parallel-label').hidden = !multiple;
  connect.textContent = multiple ? '使用所选信令节点' : '进入所选部署';
  function save() {
    connect.disabled = !rows.some(r => r.selected);
    try { localStorage.setItem(key, JSON.stringify({rows, open:section.open, parallel:parallel.checked})); }
    catch { status.textContent = '当前环境无法保存节点，选择仅在本次打开期间有效。'; }
  }
  let drag = null;
  function reorder(from, to) {
    if (from === to || to < 0 || to >= rows.length) return;
    const items = [...list.children], next = items[to], current = items[from];
    const before = new Map(items.map(el => [el, el.getBoundingClientRect().top]));
    rows.splice(to, 0, rows.splice(from, 1)[0]);
    if (from < to) next.after(current); else next.before(current);
    if (!matchMedia('(prefers-reduced-motion: reduce)').matches) {
      for (const el of items) {
        if (el === drag?.el) continue;
        const delta = before.get(el) - el.getBoundingClientRect().top;
        if (delta) el.animate([{transform:'translateY(' + delta + 'px)'},{transform:'none'}], {duration:130,easing:'ease-out'});
      }
    }
  }
  function finish(evt) {
    if (!drag || evt.pointerId !== drag.pointer) return;
    const {el} = drag;
    drag = null; el.style.transform = ''; el.classList.remove('active');
    if (list.hasPointerCapture(evt.pointerId)) list.releasePointerCapture(evt.pointerId);
    save();
  }
  list.addEventListener('pointerdown', evt => {
    const grip = evt.target.closest('.grip');
    if (!grip || drag || !evt.isPrimary || evt.button !== 0) return;
    const el = grip.closest('li');
    drag = {el, pointer:evt.pointerId, offset:evt.clientY - el.getBoundingClientRect().top};
    el.classList.add('active'); list.setPointerCapture(evt.pointerId); evt.preventDefault();
  });
  list.addEventListener('pointermove', evt => {
    if (!drag || drag.pointer !== evt.pointerId) return;
    const el = drag.el;
    el.style.transform = '';
    const top = evt.clientY - drag.offset, center = top + el.offsetHeight / 2;
    const items = [...list.children], from = items.indexOf(el);
    let to = 0;
    for (const item of items) {
      if (item === el) continue;
      const rect = item.getBoundingClientRect();
      if (center > rect.top + rect.height / 2) to++;
    }
    reorder(from, to);
    el.style.transform = 'translateY(' + (top - el.getBoundingClientRect().top) + 'px)';
  });
  for (const event of ['pointerup','pointercancel','lostpointercapture']) list.addEventListener(event, finish);
  function render() {
    list.textContent = '';
    for (const row of rows) {
      const li = document.createElement('li'), grip = document.createElement('button');
      grip.className = 'grip'; grip.type = 'button'; grip.textContent = '☰';
      grip.setAttribute('aria-label','拖动排序，或使用上下方向键：' + row.url);
      grip.addEventListener('keydown', evt => {
        if (!['ArrowUp','ArrowDown'].includes(evt.key)) return;
        evt.preventDefault(); const from = rows.indexOf(row);
        reorder(from, from + (evt.key === 'ArrowUp' ? -1 : 1)); grip.focus(); save();
      });
      const label = document.createElement('label'), input = document.createElement('input'), text = document.createElement('span');
      label.className = 'row-label'; input.type = multiple ? 'checkbox' : 'radio'; input.name = 'node'; input.checked = row.selected;
      input.addEventListener('change', () => {
        if (!multiple) rows.forEach(r => { r.selected = false; });
        row.selected = input.checked; save();
      });
      text.className = 'endpoint'; text.textContent = row.url; label.append(input,text);
      const remove = document.createElement('button'); remove.type = 'button'; remove.className = 'remove'; remove.textContent = '移除';
      remove.setAttribute('aria-label','移除 ' + row.url);
      remove.addEventListener('click', () => {
        rows.splice(rows.indexOf(row),1);
        if (!multiple && row.selected && rows.length) rows[0].selected = true;
        render(); save();
      });
      li.append(grip,label,remove); list.append(li);
    }
    connect.disabled = !rows.some(r => r.selected);
  }
  get('#add').addEventListener('submit', evt => {
    evt.preventDefault(); let url;
    try { url = normalize(address.value); } catch { status.textContent = '请输入 ' + provider.scheme + '// 开头的地址，不要包含账号、密码、查询参数或片段。'; return; }
    if (rows.some(r => r.url === url)) {status.textContent = '该节点已在列表中。';return;}
    if (rows.length >= 32) {status.textContent = '已达到 32 个节点上限。';return;}
    if (!multiple) rows.forEach(r => {r.selected = false;});
    rows.push({url, selected:true}); address.value = ''; status.textContent = '';render();save();
  });
  section.addEventListener('toggle', save); parallel.addEventListener('change', save);
  connect.addEventListener('click', () => {
    const selected = rows.filter(row => row.selected);
    if (!selected.length) return;
    if (!multiple) { location.assign(selected[0].url); return; }
    const fragment = new URLSearchParams();
    selected.forEach(row => fragment.append('server',row.url));
    if (parallel.checked) fragment.set('mode','parallel');
    location.assign('../crossdesk/index.html#' + fragment);
  });
  render();
}
