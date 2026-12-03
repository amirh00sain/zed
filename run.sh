#!/usr/bin/env bash
# One-shot setup + launcher for browserproxy.
#   1. creates the local CA if missing
#   2. installs it into the system trust store (and the browser's NSS DB)
#   3. starts the proxy as a user systemd service (or in the background)
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
PROJECT="$HERE/browserproxy"
[ -f "$PROJECT/Cargo.toml" ] || PROJECT="$HERE"
BIN="$PROJECT/target/release/browserproxy"

CA_DIR="${HOME}/.config/browserproxy"
CA_CRT="$CA_DIR/ca.crt.pem"
CA_KEY="$CA_DIR/ca.key.pem"
ANCHOR="/etc/ca-certificates/trust-source/anchors/browserproxy-local-ca.crt"
SUDO_PASS="${SUDO_PASS:-}"
PORT="${PORT:-8080}"
BENIGN="${BENIGN:-google.com}"

# Ask the user for the sudo password only when sudo actually needs one.
if ! sudo -n -v >/dev/null 2>&1 && [ -z "$SUDO_PASS" ]; then
    echo -n "sudo password for CA install: " >&2
    read -rs SUDO_PASS
    echo >&2
fi

sudo_run() {
    if [ -n "$SUDO_PASS" ]; then
        printf '%s\n' "$SUDO_PASS" | sudo -S -p '' "$@"
    else
        sudo "$@"
    fi
}

echo "==> CA"
mkdir -p "$CA_DIR"
if [ ! -s "$CA_CRT" ] || [ ! -s "$CA_KEY" ]; then
    openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
        -keyout "$CA_KEY" -out "$CA_CRT" -days 3650 \
        -subj "/CN=BrowserProxy Local CA" \
        -addext "basicConstraints=critical,CA:TRUE" \
        -addext "keyUsage=critical,keyCertSign,cRLSign" >/dev/null 2>&1
    chmod 600 "$CA_KEY"
    echo "    generated $CA_CRT"
else
    echo "    already exists: $CA_CRT"
fi

echo "==> system trust store"
if ! sudo_run install -m 644 "$CA_CRT" "$ANCHOR" 2>/dev/null; then
    echo "    FAILED: could not install CA (wrong sudo password?)" >&2
    exit 1
fi
if ! sudo_run update-ca-trust >/dev/null 2>&1; then
    echo "    FAILED: update-ca-trust" >&2
    exit 1
fi
echo "    installed $ANCHOR + update-ca-trust"

echo "==> browser NSS trust"
if command -v certutil >/dev/null 2>&1 && [ -d "${HOME}/.pki/nssdb" ]; then
    certutil -d "sql:${HOME}/.pki/nssdb" -A -t 'C,,' \
        -n 'BrowserProxy Local CA' -i "$CA_CRT" 2>/dev/null || true
    echo "    ok"
else
    echo "    skipped (certutil/NSS DB not found)"
fi

echo "==> binary"
if [ ! -x "$BIN" ]; then
    (cd "$PROJECT" && cargo build --release -q)
fi
[ -x "$BIN" ] || { echo "    FAILED: no binary at $BIN" >&2; exit 1; }
echo "    $BIN"

echo "==> proxy on 127.0.0.1:${PORT}"
UNIT="${HOME}/.config/systemd/user/browserproxy.service"
mkdir -p "$(dirname "$UNIT")"
cat > "$UNIT" <<EOF
[Unit]
Description=Local DoH/SNI-shielding HTTP proxy for the browser
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=$BIN $PORT $BENIGN
Restart=always
RestartSec=2

[Install]
WantedBy=default.target
EOF

if systemctl --user is-system-running >/dev/null 2>&1; then
    systemctl --user daemon-reload
    systemctl --user enable browserproxy.service >/dev/null 2>&1
    systemctl --user restart browserproxy.service
    sleep 1
    systemctl --user is-active browserproxy.service
else
    pkill -x browserproxy 2>/dev/null || true
    nohup "$BIN" "$PORT" "$BENIGN" >/tmp/browserproxy.log 2>&1 &
    echo $! > /tmp/browserproxy.pid
    echo "    started pid $(cat /tmp/browserproxy.pid)"
fi

echo
echo "Done. Set browser HTTP + HTTPS proxy to 127.0.0.1:${PORT} and restart the browser."
echo "Test: curl -x http://127.0.0.1:${PORT} -sSL -o /dev/null -w '%{http_code}\\n' https://www.youtube.com"
