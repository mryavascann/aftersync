#!/bin/bash
# A pool that is not in this server: a file system of its own on a disk that answers MS later. far.sh make | far.sh MS
# far.sh stop | far.sh go: it does not answer at all, until it goes on with what it was asked.
set -euo pipefail
if [ "$1" = make ]; then
  modprobe dm-delay 2>/dev/null || { apt-get install -y -q "linux-modules-extra-$(uname -r)" >/tmp/extra.log 2>&1 || tail -3 /tmp/extra.log; modprobe dm-delay; }
  truncate -s ${POOL_DISK:-24G} /pool.disk; loop=$(losetup --direct-io=on -f --show /pool.disk); mkfs.ext4 -q -F -E lazy_itable_init=1,lazy_journal_init=1,nodiscard "$loop"
  echo "0 $(blockdev --getsz "$loop") delay $loop 0 0" | dmsetup create far; mkdir -p /var/lib/virtax-pool; mount /dev/mapper/far /var/lib/virtax-pool; dmsetup table far
elif [ "$1" = stop ]; then dmsetup suspend --noflush --nolockfs far
elif [ "$1" = go ]; then dmsetup resume far
else
  loop=$(dmsetup table far | awk '{print $4}'); dmsetup suspend far; echo "0 $(blockdev --getsz /dev/mapper/far) delay $loop 0 $1" | dmsetup reload far; dmsetup resume far; dmsetup table far
  [ "$1" -lt 1000 ] || exit 0
  python3 - <<'PY'
import os, time
f = os.open("/var/lib/virtax-pool/.probe", os.O_RDWR | os.O_CREAT | os.O_DSYNC); os.write(f, b"x" * 4096); t = time.monotonic()
for _ in range(10): os.pwrite(f, b"y" * 4096, 0)
print("a synced write takes", round((time.monotonic() - t) * 100, 2), "ms")
PY
fi
