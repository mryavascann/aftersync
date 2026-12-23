#!/usr/bin/env bash
# Puts aftersync on a server that runs virtax: a program, two units, and from then on a gate at every machine's tap.
#   sudo ./install.sh            the program built from this checkout, or the released one when there is no checkout
#   sudo ./install.sh remove     takes all of it away again; machines and their disks are not touched
set -euo pipefail
REPO=${AFTERSYNC_REPO:-mryavascann/aftersync}
BIN=/usr/local/bin/aftersync UNITS=/etc/systemd/system
say() { printf '%s\n' "$*"; }
stop() { printf 'aftersync is not installed: %s\n' "$*" >&2; exit 1; }
[ "$(id -u)" = 0 ] || stop "run it as root"

if [ "${1:-}" = remove ]; then
  # The second one is stopped only once systemd has forgotten that the storage server requires it, or both would stop.
  systemctl disable --quiet aftersync.service aftersync-mend.service 2>/dev/null || true
  systemctl stop aftersync.service 2>/dev/null || true
  rm -f "$UNITS/aftersync.service" "$UNITS/aftersync-mend.service"; systemctl daemon-reload
  systemctl stop aftersync-mend.service 2>/dev/null || true
  [ ! -x "$BIN" ] || "$BIN" off
  rm -f "$BIN"; rm -rf /var/lib/aftersync /var/lib/virtax/storage/aftersync-aside
  say "aftersync is gone; what machines say leaves at once again"; exit 0
fi

for tool in ip tc systemctl; do command -v "$tool" >/dev/null || stop "$tool is not there"; done
grep -q bpf_struct_ops_Qdisc_ops /sys/kernel/btf/vmlinux 2>/dev/null || stop "this kernel ($(uname -r)) takes no packet queue written in eBPF; it needs CONFIG_NET_SCH_BPF, which Ubuntu, Debian and Fedora set"
[ -f /etc/virtax/control.toml ] && command -v virtax-control >/dev/null || stop "this server is not a virtax control node; aftersync reads there which layers a disk has"
[ -d /var/lib/virtax/storage ] || stop "this server has no virtax storage"

here=$(cd "$(dirname "${BASH_SOURCE[0]:-.}")" && pwd)
if [ -n "${AFTERSYNC_BINARY:-}" ]; then from=$AFTERSYNC_BINARY
elif [ -x "$here/target/release/aftersync" ]; then from=$here/target/release/aftersync
else
  work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
  base=${AFTERSYNC_FROM:-https://github.com/$REPO/releases/latest/download}
  curl -fsSL --retry 3 -o "$work/aftersync.tar.gz" "$base/aftersync-linux-$(uname -m).tar.gz"
  curl -fsSL --retry 3 -o "$work/sums" "$base/SHA256SUMS"
  (cd "$work" && grep " aftersync-linux-$(uname -m).tar.gz\$" sums | sed 's/aftersync-linux-[^ ]*/aftersync.tar.gz/' | sha256sum -c --quiet - && tar xzf aftersync.tar.gz)
  from=$work/aftersync here=$work
fi
"$from" check || stop "nothing was changed on this server"
install -m 755 "$from" "$BIN.new" && mv "$BIN.new" "$BIN"
install -m 644 "$here/install/aftersync.service" "$here/install/aftersync-mend.service" "$UNITS/"
systemctl daemon-reload
systemctl enable --quiet aftersync-mend.service aftersync.service
systemctl start aftersync-mend.service
systemctl restart aftersync.service
# Until every machine that runs has its gate, the gate knows what is under it, and what was said before is in the pool.
for _ in $(seq 100); do
  now=$("$BIN" status) taps=$(ls /sys/class/net | grep -c '^virtax-x' || true)
  [ "$(grep -c '^virtax-x' <<<"$now" || true)" -lt "$taps" ] || grep -qE 'not told yet|no disk is known|before their gates stood' <<<"$now" || break
  sleep .1
done
printf '%s\n' "$now"
say "aftersync is on: nothing leaves a machine until what it wrote before is in the pool"
