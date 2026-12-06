const loopbackAuthority = /^(?:localhost|127\.0\.0\.1|\[::1\])(?::[0-9]+)?$/i;

export function parseHostOrigin(value) {
  const match = /^(https?):\/\/([^/?#@\\\s\x00-\x1f\x7f]+)\/?$/i.exec(value.trim());
  if (!match || match[2].endsWith(':')) {
    return null;
  }

  const [, scheme, authority] = match;
  if (scheme.toLowerCase() === 'http' && !loopbackAuthority.test(authority)) {
    return null;
  }

  try {
    return new URL(match[0]).origin;
  } catch {
    return null;
  }
}
