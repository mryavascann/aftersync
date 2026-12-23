#!/usr/bin/env bash
# What the video is drawn from, recorded on a server that prove/node.sh has made a virtax node. Run as a user that may use sudo.
#   record.sh silent-0 | alone-1 | gone-5   a death of the server, moment by moment, with a pool that many ms away
#   record.sh terminal                    aftersync is installed, killed and removed in a terminal while clients add rows
set -euo pipefail
mkdir -p out
py() { sudo env FAR="$1" PATH="$PATH" VIRTAX_API="$VIRTAX_API" VIRTAX_API_KEY="$VIRTAX_API_KEY" PYTHONPATH=prove python3 "${@:2}"; }
if [ "$1" != terminal ]; then
  kind=${1%-*}; case $kind in silent) long=9 ;; alone) long=8 ;; *) long=5 ;; esac
  py "${1#*-}" film/film.py "out/$1.json" "$kind" "$long"; exit
fi
py 1 film/under.py & under=$!
until [ -s /tmp/under.tsv ]; do sleep 1; kill -0 $under; done
cat > /tmp/shown.sh <<'IN'
say() { printf '\n$ %s\n' "$*"; sleep .6; "$@"; sleep 1; }
say sudo ./install.sh
say sudo aftersync status
say sudo systemctl kill -s KILL aftersync
say sudo aftersync status
sleep 1.5
say systemctl is-active aftersync
say sudo ./install.sh remove
IN
COLUMNS=118 script -q -e --log-out out/terminal.out --log-timing out/terminal.tim -c "stty cols 118 rows 34; bash /tmp/shown.sh" >/dev/null
wait $under
