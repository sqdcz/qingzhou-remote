const key = 'qingzhou.website.session';

export function session() {
  try {
    const value = JSON.parse(sessionStorage.getItem(key));
    return value && typeof value.token === 'string' && Date.now() < value.expires ? value : null;
  } catch {
    return null;
  }
}

export function saveSession(value) {
  if (value) sessionStorage.setItem(key, JSON.stringify(value));
  else sessionStorage.removeItem(key);
}

const entry = document.querySelector('[data-account-entry]');
if (entry && session()) entry.textContent = '我的账号';
