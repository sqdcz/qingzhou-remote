import { Writer } from './protocol.mjs';

const KEYS = new Map([
  ['Backspace', 8, 22], ['Tab', 9, 23], ['Enter', 13, 36], ['NumpadEnter', 13, 104],
  ['ShiftLeft', 160, 50], ['ShiftRight', 161, 62], ['ControlLeft', 162, 37], ['ControlRight', 163, 105],
  ['AltLeft', 164, 64], ['AltRight', 165, 108], ['CapsLock', 20, 66], ['Space', 32, 65],
  ['PageUp', 33, 112], ['PageDown', 34, 117], ['End', 35, 115], ['Home', 36, 110],
  ['ArrowLeft', 37, 113], ['ArrowUp', 38, 111], ['ArrowRight', 39, 114], ['ArrowDown', 40, 116],
  ['Insert', 45, 118], ['Delete', 46, 119], ['MetaLeft', 91, 133], ['MetaRight', 92, 134],
  ['Semicolon', 186, 47], ['Equal', 187, 21], ['Comma', 188, 59], ['Minus', 189, 20],
  ['Period', 190, 60], ['Slash', 191, 61], ['Backquote', 192, 49], ['BracketLeft', 219, 34],
  ['Backslash', 220, 51], ['BracketRight', 221, 35], ['Quote', 222, 48],
  ...Array.from('QWERTYUIOP', (letter, i) => ['Key' + letter, letter.charCodeAt(0), 24 + i]),
  ...Array.from('ASDFGHJKL', (letter, i) => ['Key' + letter, letter.charCodeAt(0), 38 + i]),
  ...Array.from('ZXCVBNM', (letter, i) => ['Key' + letter, letter.charCodeAt(0), 52 + i]),
  ...Array.from('1234567890', (digit, i) => ['Digit' + digit, digit.charCodeAt(0), 10 + i]),
  ...Array.from({ length: 12 }, (_, i) => ['F' + (i + 1), 112 + i, i < 10 ? 67 + i : 85 + i]),
].map(([code, windows, x11]) => [code, [windows, x11]]));

const BUTTON_MASKS = [1, 2, 4]; // Native left/right/middle in PointerEvent.buttons order.

export function mousePayload(x, y, action, buttonOrDelta) {
  const writer = new Writer().u32(0).u32(x).u32(y).u32(action);
  if (action !== 0) writer.u32(buttonOrDelta); // i32 wheel values share the same two's-complement bytes
  return writer.finish();
}

export function keyPayload(code, down) {
  return new Writer().u32(1).u32(code).bool(down).finish();
}

export function installInput(canvas, session, getScreen, leaveControl, localPointer) {
  const scope = new AbortController();
  const keys = new Map();
  const buttons = new Set();
  let captured;
  let pendingMove;
  let moveAnimation = 0;
  let lastPoint;
  const listen = (target, event, callback, options) => target.addEventListener(event, callback, {
    ...options, signal: scope.signal,
  });

  function point(event) {
    const { left, top, width, height } = canvas.getBoundingClientRect();
    const screen = getScreen();
    if (!screen || !width || !height) return undefined;
    return [
      Math.max(0, Math.min(screen.width - 1, Math.floor((event.clientX - left) / width * screen.width))),
      Math.max(0, Math.min(screen.height - 1, Math.floor((event.clientY - top) / height * screen.height))),
    ];
  }

  function showPointer(event) {
    const rect = canvas.getBoundingClientRect();
    const x = (event.clientX - rect.left) / rect.width;
    const y = (event.clientY - rect.top) / rect.height;
    localPointer?.(x >= 0 && x < 1 && y >= 0 && y < 1 ? [x, y] : undefined);
  }

  function sendMove() {
    cancelAnimationFrame(moveAnimation);
    moveAnimation = 0;
    if (pendingMove) {
      const next = pendingMove;
      pendingMove = undefined;
      if (session.input(mousePayload(...next, 0), true)) lastPoint = next;
    }
  }

  function releaseButtons() {
    cancelAnimationFrame(moveAnimation);
    moveAnimation = 0;
    pendingMove = undefined;
    const held = [...buttons];
    buttons.clear();
    if (captured !== undefined && canvas.hasPointerCapture(captured)) canvas.releasePointerCapture(captured);
    captured = undefined;
    localPointer?.();
    for (const button of held) session.input(mousePayload(...lastPoint, 2, button));
  }

  function release() {
    releaseButtons();
    const held = [...keys.values()];
    keys.clear();
    for (const code of held) session.input(keyPayload(code, false));
  }

  function updateButtons(mask, next) {
    for (const [button, bit] of BUTTON_MASKS.entries()) {
      const down = (mask & bit) !== 0;
      if (down === buttons.has(button)) continue;
      sendMove();
      if (session.input(mousePayload(...next, down ? 1 : 2, button))) {
        if (down) buttons.add(button);
        else buttons.delete(button);
        lastPoint = next;
      }
    }
  }

  listen(canvas, 'pointerdown', event => {
    const next = point(event);
    if (!event.isPrimary || !next || !(event.buttons & 7) || captured !== undefined) return;
    event.preventDefault();
    showPointer(event);
    canvas.focus({ preventScroll: true });
    canvas.setPointerCapture(event.pointerId);
    captured = event.pointerId;
    updateButtons(event.buttons, next);
  });
  listen(canvas, 'pointerleave', () => localPointer?.());
  listen(canvas, 'pointerenter', event => { if (event.isPrimary) showPointer(event); });
  listen(canvas, 'pointermove', event => {
    if (event.isPrimary) showPointer(event);
    if (!event.isPrimary || document.activeElement !== canvas ||
        (captured !== undefined && event.pointerId !== captured)) return;
    const next = point(event);
    if (!next) return;
    if (captured === event.pointerId) updateButtons(event.buttons, next);
    pendingMove = next;
    if (!moveAnimation) moveAnimation = requestAnimationFrame(sendMove);
  });
  listen(canvas, 'pointerup', event => {
    if (event.pointerId !== captured) return;
    updateButtons(0, point(event) ?? lastPoint);
    releaseButtons();
    if (event.pointerType === 'mouse') showPointer(event);
  });
  for (const type of ['pointercancel', 'lostpointercapture']) {
    listen(canvas, type, event => { if (event.pointerId === captured) releaseButtons(); });
  }
  listen(canvas, 'wheel', event => {
    const next = point(event);
    if (document.activeElement !== canvas || !next || !event.deltaY || event.ctrlKey) return;
    event.preventDefault();
    sendMove();
    if (session.input(mousePayload(...next, 0), true)) {
      lastPoint = next;
      session.input(mousePayload(...next, 3, -Math.sign(event.deltaY)), true);
    }
  }, { passive: false });
  listen(canvas, 'contextmenu', event => event.preventDefault());
  listen(canvas, 'keydown', event => {
    if (event.code === 'Escape') {
      event.preventDefault();
      leaveControl();
      return;
    }
    if (event.isComposing) return;
    const platform = getScreen()?.platform;
    const code = KEYS.get(event.code)?.[platform === 2 ? 1 : 0];
    if (code === undefined) return;
    event.preventDefault();
    // Focus loss releases held keys. Only a fresh press can re-arm one.
    if (event.repeat && !keys.has(event.code)) return;
    if (session.input(keyPayload(code, true))) keys.set(event.code, code);
  });
  listen(canvas, 'keyup', event => {
    if (!keys.has(event.code)) return;
    event.preventDefault();
    const code = keys.get(event.code);
    keys.delete(event.code);
    session.input(keyPayload(code, false));
  });
  listen(canvas, 'blur', release);
  listen(window, 'blur', release);
  listen(document, 'visibilitychange', () => { if (document.hidden) release(); });
  return () => {
    scope.abort();
    release();
  };
}
