#!/usr/bin/python3
"""Forced SSH command for the unprivileged public web connector account."""
import datetime
import json
import os
from pathlib import Path
import re
import tempfile


command = os.environ.get('SSH_ORIGINAL_COMMAND', '')
match = re.fullmatch(r'lease (https://[a-z0-9]+(?:-[a-z0-9]+)*[.]trycloudflare[.]com)', command)
if not match:
    raise SystemExit(2)
folder = Path('/var/lib/qingzhou-web-lease')
expires = datetime.datetime.now(datetime.timezone.utc) + datetime.timedelta(minutes=5)
entry = {'origin': match[1], 'expiresAt': expires.isoformat().replace('+00:00', 'Z')}
with tempfile.NamedTemporaryFile('w', dir=folder, delete=False) as output:
    json.dump(entry, output)
    os.fchmod(output.fileno(), 0o644)
os.replace(output.name, folder / 'entry.json')
