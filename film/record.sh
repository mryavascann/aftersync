#!/usr/bin/env bash
# Films what the video shows, on a screen that film/screen.sh gives this server. Run as a user that may use sudo.
#   record.sh node     on a server that prove/node.sh has made a virtax node: aftersync is installed, killed and removed while
#                      clients add rows; then the server dies with plain virtax, and with aftersync. Writes the rows as well
#   record.sh silent-0 the same deaths on such a node without a screen, only the rows; the pool falls silent 3 s before the end,
#                      and is that many ms away
#   record.sh proof    on a server that has nothing on it: ./prove.sh short, from beginning to end
set -euo pipefail
cd "$(dirname "$0")/.."; mkdir -p out; rm -f /tmp/film-?.tsv /tmp/under.tsv
if [ "$1" = proof ]; then exec bash film/screen.sh out/proof.mp4 "bash film/typed.sh ./prove.sh short"; fi
root="sudo env PATH=$PATH VIRTAX_API=$VIRTAX_API VIRTAX_API_KEY=$VIRTAX_API_KEY PYTHONPATH=prove"
if [[ "$1" = *-* ]]; then exec $root FAR="${1#*-}" python3 film/film.py "out/$1.json" "${1%-*}" 9; fi
failed=0
$root FAR="${FAR:-1}" MACHINE=installing python3 film/under.py > out/under.log 2>&1 & under=$!
until [ -s /tmp/under.tsv ]; do sleep 1; kill -0 $under; done
bash film/screen.sh out/program.mp4 "bash film/typed.sh" "python3 film/watch.py /tmp/under.tsv" "$root python3 film/server.py" || failed=1
wait $under || failed=1
bash film/screen.sh out/deaths.mp4 "$root FAR=${FAR:-1} SCREEN=\$(tty) python3 film/film.py out/deaths.json silent 20 6 > out/deaths.log 2>&1" \
  "python3 film/watch.py /tmp/film-0.tsv /tmp/film-1.tsv" "$root python3 film/server.py" || failed=1
tail -n 40 out/under.log out/deaths.log; exit $failed
