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

const BUTTONS = [0, 2, 1];  // DOM left/middle/right → native left/right/middle

export function mousePayload(x, y, action, buttonOrDelta) {
  const writer = new Writer().u32(0).u32(x).u32(y).u32(action);
  if (action !== 0) writer.u32(buttonOrDelta); // i32 wheel values share the same two's-complement bytes
  return writer.finish();
}

export function keyPayload(code, down) {
  return new Writer().u32(1).u32(code).bool(down).finish();
}

export function installInput(canvas, session, getScreen, leaveControl) {
  const scope = new AbortController();
  const keys = new Map();
  const buttons = new Map();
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

  function sendMove() {
    cancelAnimationFrame(moveAnimation);
    moveAnimation = 0;
    if (pendingMove) {
      const next = pendingMove;
      pendingMove = undefined;
      if (session.input(mousePayload(...next, 0), true)) lastPoint = next;
    }
  }

  function release() {
    cancelAnimationFrame(moveAnimation);
    moveAnimation = 0;
    pendingMove = undefined;
    const heldKeys = [...keys.values()];
    const heldButtons = [...buttons.values()];
    keys.clear();
    buttons.clear();
    for (const code of heldKeys) session.input(keyPayload(code, false));
    for (const button of heldButtons) session.input(mousePayload(...lastPoint, 2, button));
  }

  listen(canvas, 'mousedown', event => {
    const button = BUTTONS[event.button];
    const next = point(event);
    if (button === undefined || !next) return;
    event.preventDefault();
    canvas.focus({ preventScroll: true });
    sendMove();
    if (session.input(mousePayload(...next, 1, button))) {
      lastPoint = next;
      buttons.set(event.button, button);
    }
  });
  listen(window, 'mousemove', event => {
    if (!buttons.size && (event.target !== canvas || document.activeElement !== canvas)) return;
    pendingMove = point(event);
    if (pendingMove && !moveAnimation) moveAnimation = requestAnimationFrame(sendMove);
  });
  listen(window, 'mouseup', event => {
    if (!buttons.has(event.button)) return;
    const button = buttons.get(event.button);
    const next = point(event) ?? lastPoint;
    sendMove();
    buttons.delete(event.button);
    session.input(mousePayload(...next, 2, button));
    lastPoint = next;
  });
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
