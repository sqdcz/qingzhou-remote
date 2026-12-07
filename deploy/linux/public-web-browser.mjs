import { lookup } from 'node:dns/promises';

export async function openPublicBrowser(chromium, origin) {
  const hostname = new URL(origin).hostname;
  const options = process.env.QINGZHOU_BROWSER
    ? { executablePath: process.env.QINGZHOU_BROWSER } : { channel: 'msedge' };
  // The monitoring workstation has an IPv4 uplink. Resolve the current public A
  // record for each run and retain the public hostname for SNI, TLS and Origin.
  const address = await lookup(hostname, { family: 4 }).catch(() => null);
  options.args = ['--disable-quic'];
  if (address) options.args.push('--host-resolver-rules=MAP ' + hostname + ' ' + address.address);
  return chromium.launch(options);
}
