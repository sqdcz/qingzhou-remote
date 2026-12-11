#!/usr/bin/env python3
"""Install an isolated nginx TLS virtual host for an existing Qingzhou API."""
import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tempfile
from urllib.request import urlopen


def render(host, port, upstream, cert, key):
    # Only the two exact WebSocket endpoints and public application routes go upstream.
    return f'''server {{
    listen {port} ssl;
    server_name {host};
    ssl_certificate {cert};
    ssl_certificate_key {key};
    ssl_protocols TLSv1.2 TLSv1.3;
    if ($host != {host}) {{ return 404; }}
    add_header X-Content-Type-Options nosniff always;
    location ~ ^/(ws|relay-ws)$ {{
        proxy_pass http://127.0.0.1:{upstream};
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection upgrade;
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_buffering off;
        proxy_read_timeout 1h;
        proxy_send_timeout 1h;
    }}
    location ~ ^/account/(?:device/(?:start|token|approve|scope|email/(?:request|approve))|login/email/(?:request|verify)|activate(?:[.](?:js|css))?|register|profile|name|sessions(?:/revoke)?|devices|logout|tailscale/devices)$ {{
        client_max_body_size 36k;
        proxy_pass http://127.0.0.1:{upstream};
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-Proto https;
        proxy_cache off;
        add_header Cache-Control "no-store" always;
        add_header Referrer-Policy "no-referrer" always;
        add_header X-Content-Type-Options nosniff always;
    }}
    location ~ ^/(viewer/?|viewer[.]html|viewer/vendor/LICENSE|donation[.]png|providers/(?:nodes|crossdesk)/(?:icons/)?[a-zA-Z0-9_.-]+|web/?|web/index[.]html|(?:viewer|host)/(?:vendor/)?[a-zA-Z0-9_.-]+[.](?:mjs|css))$ {{
        proxy_pass http://127.0.0.1:{upstream};
        proxy_set_header Host $http_host;
        proxy_set_header X-Forwarded-Proto https;
    }}
    location / {{ return 404; }}
}}
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('host', help='public hostname covered by the certificate')
    parser.add_argument('cert', type=Path, help='full certificate chain PEM')
    parser.add_argument('key', type=Path, help='private key PEM path')
    parser.add_argument('--api-port', type=int, required=True)
    parser.add_argument('--listen-port', type=int, default=443)
    args = parser.parse_args()
    if not re.fullmatch(r'[a-z0-9]+(?:[a-z0-9-]*[a-z0-9])?(?:[.][a-z0-9]+(?:[a-z0-9-]*[a-z0-9])?)*', args.host):
        parser.error('invalid hostname')
    for port in (args.api_port, args.listen_port):
        if not 1 <= port <= 65535:
            parser.error('invalid port')
    for path in (args.cert, args.key):
        if not path.is_absolute() or not re.fullmatch(r'/[a-zA-Z0-9/_.-]+', str(path)) or not path.is_file():
            parser.error('expected absolute certificate and key paths')
    web = Path(__file__).resolve().parents[2] / 'web'
    for uri, file in [('/viewer', 'viewer.html'), ('/web', 'index.html')] + [
        ('/' + p.relative_to(web).as_posix(), p.relative_to(web))
        for category in ('host', 'viewer', 'providers') for p in sorted((web / category).rglob('*'))
        if p.suffix in ('.html', '.mjs', '.js', '.css', '.png') and not p.name.endswith('.test.mjs')]:
        with urlopen(f'http://127.0.0.1:{args.api_port}{uri}', timeout=5) as response:
            if hashlib.sha256(response.read()).digest() != hashlib.sha256((web / file).read_bytes()).digest():
                raise SystemExit(f'Running API has different embedded content for {uri}. Deploy the matching API binary first.')
    dest = Path('/etc/nginx/conf.d') / f'qingzhou-web-{args.host}.conf'
    config = render(args.host, args.listen_port, args.api_port, args.cert, args.key).encode()
    with tempfile.NamedTemporaryFile(dir=dest.parent) as stage:
        stage.write(config)
        stage.flush()
        try:
            os.link(stage.name, dest)
            created = True
        except FileExistsError:
            if dest.read_bytes() != config:
                raise SystemExit(f'Existing configuration differs: {dest}')
            created = False
        try:
            test = subprocess.run(['nginx', '-T'], capture_output=True, check=True)
            if f'# configuration file {dest}:'.encode() not in test.stdout or b'conflicting server name' in test.stderr:
                raise SystemExit('nginx excludes this configuration or reports a conflicting server name')
            subprocess.run(['systemctl', 'reload', 'nginx'], check=True)
        except BaseException:
            if created:
                dest.unlink()
            raise
    print(f'Loaded {dest}. Verify the public HTTPS origin from outside the server.')


if __name__ == '__main__':
    main()
