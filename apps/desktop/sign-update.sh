#!/usr/bin/env bash
# Keep the detached update signature compatible with previously installed versions.
set -euo pipefail
umask 077
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
python3 - "$tmp" <<'PY'
from pathlib import Path
import base64, os, sys
for key, name in [('ARCO_SIGNING_PRIVATE_KEY','private'),('ARCO_UPDATER_PUBKEY','public')]:
    Path(sys.argv[1],name).write_bytes(base64.b64decode(os.environ[key].strip(),validate=True))
PY
unset ARCO_SIGNING_PRIVATE_KEY
password=${ARCO_SIGNING_PASSWORD:-}
unset ARCO_SIGNING_PASSWORD
printf '%s\n' "$password" | minisign -S -s "$tmp/private" -m "$1" -x "$tmp/sig"
minisign -V -H -p "$tmp/public" -m "$1" -x "$tmp/sig"
base64 < "$tmp/sig" | tr -d '\n' > "$1.sig"
