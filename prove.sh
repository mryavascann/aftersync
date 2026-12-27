#!/usr/bin/env bash
# What a server's death takes with it, with and without aftersync, measured here.
#   ./prove.sh            about 6 minutes, on a server that has nothing on it: Ubuntu 26.04 with /dev/kvm; ours had 16 GiB of memory
#   ./prove.sh short      about 5 minutes: two deaths with plain virtax and two with aftersync
# It makes the server a virtax node of its own, has clients in another network namespace add rows to a Postgres in a machine,
# and lets the server die under them. What those clients were told is written down outside; what is there afterwards is counted.
set -euo pipefail
cd "$(dirname "$0")"
stop() { printf 'nothing was done: %s\n' "$*" >&2; exit 1; }
[ "$(id -u)" != 0 ] || stop "run it as a user that may use sudo; virtax's installer reaches this server over SSH as that user"
[ -e /dev/kvm ] || stop "there is no /dev/kvm here, and a virtax node needs it"
[ -e /var/lib/virtax/.aftersync-proves ] || ! [ -e /etc/virtax ] || stop "this server is a virtax node already, and this would kill it again and again"

sudo apt-get -qq update && sudo apt-get -qq install -y gcc make pkg-config clang libbpf-dev libelf-dev zlib1g-dev iproute2 ethtool python3-psycopg openssh-server >/dev/null
if [ ! -x target/release/aftersync ]; then
  command -v cargo >/dev/null || { curl -fsSL https://sh.rustup.rs | sh -s -- -y --profile minimal >/dev/null; . "$HOME/.cargo/env"; }
  cargo build --release
fi
state=$HOME/.aftersync-proves
if [ ! -f "$state" ]; then
  mountpoint -q /var/lib/virtax-pool || sudo bash prove/far.sh make     # the pool has a disk of its own, that answers later, or for a while not at all
  KEEP_IN=$state WAN=1 OWN=1 POOL_FILE=/var/lib/virtax-pool/pool.img POOL=20GiB bash prove/node.sh; chmod 600 "$state"; sudo touch /var/lib/virtax/.aftersync-proves
fi
set -a; . "$state"; set +a
run() { sudo env FAR=5 PATH="$PATH" VIRTAX_API="$VIRTAX_API" VIRTAX_API_KEY="$VIRTAX_API_KEY" PYTHONPATH=prove python3 "prove/$1" "out/$2.json" "${@:3}" >"out/$2.log" 2>&1 || { tail -40 "out/$2.log"; exit 1; }; }
mkdir -p out
if [ "${1:-}" = short ]; then
  run cut.py cut silentx1 powerx1
  python3 prove/table.py out/cut.json
else
  run cut.py cut gonex1 silentx1 powerx1 copyx1
  run order.py order gone@100x2
  python3 prove/table.py out/cut.json out/order.json
fi
