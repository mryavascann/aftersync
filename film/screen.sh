#!/usr/bin/env bash
# Gives a server that has no screen one, and films it: what is seen in the video was on that screen, at that time.
#   screen.sh OUT.mp4 MAIN                    one command on the whole screen
#   screen.sh OUT.mp4 MAIN CLIENTS SERVER     CLIENTS on the left, SERVER at the right above MAIN
# Ends when MAIN does, with what MAIN ended with. OUT.mp4.begins says when the film begins, in seconds since 1970.
set -euo pipefail
out=$1 main=$2 clients=${3:-} server=${4:-}
export DISPLAY=:7 LANG=C.UTF-8
Xvfb :7 -screen 0 1920x1080x24 -br -nolisten tcp >/dev/null 2>&1 & screen=$!
fits() { awk '/Width:/ { w = $2 } /Height:/ { h = $2 } END { if (w > 28 && h > 28) print int(1892 / ((w - 28) / 20)), int(1052 / ((h - 28) / 10)) }'; }
tm() { tmux -L film -f /dev/null "$@"; }
trap 'tm kill-server 2>/dev/null || true; kill $screen 2>/dev/null || true' EXIT
until xdpyinfo >/dev/null 2>&1; do sleep .1; kill -0 $screen; done
look() { opts=(-b 14 -bw 0 -fa 'DejaVu Sans Mono' -fs "$1" -bg '#1D1F21' -fg '#E8EAEB' +sb -uc); }
# As many letters as fit: a small window says how large one is. If it does not say so in time, a size that is known to fit.
look 22; xterm "${opts[@]}" -T probe -geometry 20x10+0+0 -e sleep 20 & probe=$!
cols='' rows=''
for _ in $(seq 60); do
  read -r cols rows < <(xwininfo -name probe 2>/dev/null | fits) || true
  [ -z "$rows" ] || break; sleep .1
done
kill $probe 2>/dev/null || true
[ -n "$rows" ] || { look 18; cols=126 rows=36; }
echo "$cols x $rows letters"
ended=$(mktemp); rm -f "$ended"
tm new-session -d -x "$cols" -y "$rows" "sleep 1.5; $main; echo \$? > $ended; sleep 600"
tm set -g status off \; set -g default-terminal tmux-256color \; set -g pane-border-style fg=colour240 \; set -g pane-active-border-style fg=colour240
if [ -n "$clients" ]; then
  tm split-window -h -b -l 43 "$clients"; tm select-pane -t 1; tm split-window -v -b -l 7 "$server"; tm select-pane -t 2
fi
xterm "${opts[@]}" -geometry "${cols}x$rows+0+0" -e tmux -L film attach & 
sleep 1
ffmpeg -nostdin -hide_banner -f x11grab -framerate 20 -video_size 1920x1080 -draw_mouse 0 -i :7 -c:v libx264 -preset ultrafast -crf 16 -g 20 -pix_fmt yuv420p "$out" 2> "$out.log" & film=$!
until [ -s "$ended" ]; do sleep .2; kill -0 $film; done
sleep 2; kill -INT $film; wait $film || true
sed -n 's/.*start: \([0-9.]*\).*/\1/p' "$out.log" | head -1 > "$out.begins"; [ -s "$out.begins" ]
exit "$(cat "$ended")"
