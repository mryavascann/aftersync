#!/usr/bin/env bash
# One virtax node on this machine, as docs.virtax.dev/setup/install/one-server says.
# EXTRA names a file with more [[cluster.*]] tables. POOL is the pool file's size.
set -euo pipefail
V=${VIRTAX_VERSION:-0.1.18}
base=https://storage.googleapis.com/virtax-releases
dir=${VIRTAX_DIR:-$HOME/one}
mkdir -p "$dir" ~/.ssh && cd "$dir"
read -r card address < <(ip -4 route get 1.1.1.1 | sed -n 's/.* dev \([^ ]*\) src \([^ ]*\).*/\1 \2/p')
# WAN: the outside is a network namespace of its own, so that callers come from another host's address.
if [ -n "${WAN:-}" ]; then
  card=wan0 address=198.51.100.10
  if ! ip link show wan0 >/dev/null 2>&1; then
    sudo ip netns add clients
    sudo ip link add wan0 type veth peer name wan1 netns clients
    sudo ip addr add $address/24 dev wan0; sudo ip link set wan0 up
    sudo ip -n clients addr add 198.51.100.20/24 dev wan1; sudo ip -n clients link set wan1 up; sudo ip -n clients link set lo up
    sudo ip netns exec clients ethtool -K wan1 tx off tso off gso off >/dev/null; sudo ethtool -K wan0 tx off tso off gso off >/dev/null
  fi
fi
echo "card=$card address=$address"
# OWN: virtax gets a file system of its own, one that can go down without this server's. Its size is a promise (a sparse
# file): the worker keeps 20 GiB of its disk free, and a hosted runner has 14 in all.
if [ -n "${OWN:-${GITHUB_ACTIONS:-}}" ] && ! mountpoint -q /var/lib/virtax; then
  sudo truncate -s 100G /virtax.img && sudo mkfs.ext4 -q -F -E lazy_itable_init=1,lazy_journal_init=1,nodiscard /virtax.img
  sudo mkdir -p /var/lib/virtax && sudo mount "$(sudo losetup --direct-io=on -f --show /virtax.img)" /var/lib/virtax
  df -h /var/lib/virtax | tail -1
fi
# The installer reaches the host over SSH, itself here.
chmod go-w ~
[ -f ~/.ssh/id_ed25519 ] || ssh-keygen -q -t ed25519 -N '' -f ~/.ssh/id_ed25519
cat ~/.ssh/id_ed25519.pub >> ~/.ssh/authorized_keys; chmod 600 ~/.ssh/authorized_keys
sudo systemctl start ssh
for _ in 1 2 3 4 5 6 7 8 9 10; do ssh-keyscan -H "$address" >> ~/.ssh/known_hosts 2>/dev/null && [ -s ~/.ssh/known_hosts ] && break; sleep 0.5; done
sudo sysctl -qw net.ipv4.conf.all.rp_filter=2
sudo iptables -I FORWARD -s 10.64.0.0/10 -j ACCEPT
sudo iptables -I FORWARD -d 10.64.0.0/10 -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
if [ ! -x virtax-install ]; then
  curl -fsSL --retry 3 -O "$base/releases/$V/SHA256SUMS"
  curl -fsSL --retry 3 -O "$base/releases/$V/virtax-install-linux-x86_64" & one=$!
  curl -fsSL --retry 3 -O "$base/releases/$V/vx-linux-x86_64.tar.gz" & two=$!
  wait "$one"; wait "$two"
  grep -E ' \*?(\./)?(virtax-install-linux-x86_64|vx-linux-x86_64\.tar\.gz)$' SHA256SUMS | sha256sum -c -
  install -m 755 virtax-install-linux-x86_64 virtax-install
  tar -xzf vx-linux-x86_64.tar.gz
  sudo install -m 755 "$(find . -type f -name vx | head -1)" /usr/local/bin/vx
fi
cat > cluster.toml <<TOML
[release]
url = "$base"
version = "$V"
[cluster]
ssh = "$USER@$address"
at = "$address"
name_servers = ["1.1.1.1", "8.8.8.8"]
[[cluster.ranges]]
name = "ports"
use = "ports"
blocks = ["$address/32"]
only = [{ from = 30000, to = 32767 }]
[[cluster.ranges]]
name = "hosts"
use = "hosts"
blocks = ["$address/32"]
[cluster.worker]
outside = "$card"
TOML
[ -n "${EXTRA:-}" ] && cat "$EXTRA" >> cluster.toml
cat >> cluster.toml <<TOML
[[control]]
name = "ctl-0"
[[worker]]
name = "worker-0"
[worker.storage.pools.local]
file = "${POOL_FILE:-/var/lib/virtax/pool.img}"
size = "${POOL:-32GiB}"
[[ingress]]
name = "ingress-0"
addresses = ["$address"]
TOML
start=$(date +%s)
./virtax-install up cluster.toml
echo "up took $(( $(date +%s) - start )) s"
key=$(cat .virtax-state/api-key)
# How the node is reached goes into the file KEEP_IN names, and the key is not said. Without it, on a runner, into the runner's own, whose log is told to hide the key.
into=${KEEP_IN:-${GITHUB_ENV:-}}
[ -n "${KEEP_IN:-}" ] || [ -z "$into" ] || echo "::add-mask::$key"
[ -z "$into" ] || printf 'VIRTAX_API=%s\nVIRTAX_API_KEY=%s\nHOST_ADDRESS=%s\n' "$address" "$key" "$address" >> "$into"
VIRTAX_API=$address VIRTAX_API_KEY=$key vx node list
