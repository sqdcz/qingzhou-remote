import { lookup, Resolver } from 'node:dns/promises';

export async function openPublicBrowser(chromium, origin) {
  const hostname = new URL(origin).hostname;
  const options = process.env.QINGZHOU_BROWSER
    ? { executablePath: process.env.QINGZHOU_BROWSER } : { channel: 'msedge' };
  // The monitoring workstation has an IPv4 uplink. Resolve the current public A
  // record for each run and retain the public hostname for SNI, TLS and Origin.
  let address = await lookup(hostname, { family: 4 }).then(record => record.address).catch(() => null);
  if (!address && hostname.endsWith('.trycloudflare.com')) {
    const resolver = new Resolver({ timeout: 2500, tries: 2 });
    resolver.setServers(['223.5.5.5', '119.29.29.29']);
    [address] = await resolver.resolve4(hostname).catch(() => []);
  }
  options.args = ['--disable-quic'];
  if (address) options.args.push('--host-resolver-rules=MAP ' + hostname + ' ' + address);
  return chromium.launch(options);
}
