#!/usr/bin/env bash
# Types commands on the screen and does them, one after the other; each is noted with its time. typed.sh [COMMAND...]: only that one.
say() { printf '%s\t%s\n' "$(date +%s.%N)" "$*" >> out/typed.tsv; printf '\n\e[1m$ %s\e[0m\n' "$*"; sleep .6; "$@"; printf '%s\tends\n' "$(date +%s.%N)" >> out/typed.tsv; sleep 1.2; }
clear
if [ $# -gt 0 ]; then say "$@"; sleep 6; exit; fi
say sudo ./install.sh
say sudo systemctl kill -s KILL aftersync
say sudo aftersync status
sleep 1.5
say systemctl is-active aftersync
say sudo ./install.sh remove
sleep 2
