#!/usr/bin/env bash
# Read-only checks for this Debian instance. Run with Windows VPN on and amn0 down.
set -euo pipefail
export LC_ALL=C
result=0
fail() { echo "FAIL: $*" >&2; result=1; }
if ip link show dev amn0 >/dev/null 2>&1; then
  echo 'amn0 is present. Windows inheritance checks do not apply.' >&2
  exit 2
fi
resolvectl status
grep -Eq '^nameserver[[:space:]]+10\.255\.255\.254[[:space:]]*$' /mnt/wsl/resolv.conf || fail 'WSL native DNS tunnel is not active'
resolvectl dns | grep -Fx 'Global: 10.255.255.254' || fail 'Unexpected global DNS'
resolvectl domain | grep -Eq '^Global:[[:space:]]*$' || fail 'Unexpected global DNS routing domains'
resolvectl dns eth0 | grep -Eq ':[[:space:]]*$' || fail 'eth0 still has its own resolver'
[[ $(readlink -f /etc/resolv.conf) == /run/systemd/resolve/stub-resolv.conf ]] || fail 'Stub link missing'
systemctl is-active --quiet amnezia-host-dns.timer || fail 'DNS timer is inactive'
/usr/local/libexec/amnezia-host-dns check || fail 'Host DNS check failed'
win=$(powershell.exe -NoProfile -NonInteractive -Command '
$ErrorActionPreference="Stop"
foreach ($name in "cli-chat-proxy.grok.com","chatgpt.com","opencode.ai") {
  foreach ($ip in [Net.Dns]::GetHostAddresses($name)) {
    "$name $($ip.IPAddressToString)"
  }
}' </dev/null | tr -d '\r')
for name in cli-chat-proxy.grok.com chatgpt.com opencode.ai; do
  windows=$(awk -v n="$name" '$1==n && $2 !~ /:/ {print $2}' <<< "$win" | sort -u)
  linux=$(dig @127.0.0.53 +short +time=3 +tries=1 "$name" A | awk '/^[0-9.]+$/' | sort -u)
  echo "$name Windows IPv4: ${windows//$'\n'/ } / WSL IPv4: ${linux//$'\n'/ }"
  [[ -n $windows && -n $linux ]] || fail "$name missing IPv4"
  if [[ $windows != "$linux" ]]; then
    echo "WARN: $name answers differ. Check caches and CDN rotation." >&2
  fi
  reply=$(dig @127.0.0.53 +noall +comments +answer +time=3 +tries=1 "$name" AAAA)
  grep -q 'status: NOERROR,' <<< "$reply" || fail "$name AAAA query failed"
  if grep -Eq '[[:space:]]AAAA[[:space:]]' <<< "$reply"; then
    fail "$name returned AAAA despite the current mosdns overseas rule"
  fi
done
for url in https://cli-chat-proxy.grok.com/v1/chat/completions https://chatgpt.com/backend-api/codex/responses; do
  curl --disable --silent --show-error --head --max-time 5 --output /dev/null \
    --write-out '%{url.host} HTTP %{http_code} TLS=%{ssl_verify_result} ttfb=%{time_starttransfer}\n' "$url" || fail "$url"
done
exit "$result"
