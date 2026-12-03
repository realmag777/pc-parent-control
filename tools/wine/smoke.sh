#!/usr/bin/env bash
# Usage (in the container): /smoke.sh /bin/pc-parent-control.exe /out
set -u
EXE=${1:-/bin/pc-parent-control.exe}
OUT=${2:-/out}
mkdir -p "$OUT"
export DISPLAY=:99
Xvfb :99 -screen 0 1600x900x24 >/dev/null 2>&1 &
sleep 2
WINE=$(command -v wine)

echo "== selftest =="
$WINE "$EXE" selftest 'C:\st' 2>/dev/null | tr -d '\r' | tee "$OUT/selftest.txt"
grep -q "SELFTEST PASSED" "$OUT/selftest.txt"; ST=$?

shot() { # lang name args...
  local lang=$1 name=$2; shift 2
  LANG=$lang LC_ALL=$lang $WINE "$EXE" ui "$@" --exit-after 7 >/dev/null 2>&1 &
  local pid=$!
  sleep 5
  import -window root "$OUT/wall-$name.png" 2>/dev/null
  wait $pid 2>/dev/null
}
echo "== screenshots =="
shot ru_RU.UTF-8 ru-hours  --demo hours --opens 16:00 --message "Сначала уроки, потом игры"
shot ru_RU.UTF-8 ru-limit  --demo limit --status "Неверный код."
shot ru_RU.UTF-8 ru-offline --demo offline
shot es_ES.UTF-8 es-manual --demo manual --message "A cenar"
shot en_US.UTF-8 en-unpaired --demo unpaired --no-code
shot ru_RU.UTF-8 ru-warn   --demo none --warn 5

echo "== setup wizard screenshots =="
setup_shot() { # lang page
  PCPC_ASSUME_ADMIN=1 LANG=$1 LC_ALL=$1 $WINE "$EXE" setup --page "$2" >/dev/null 2>&1 &
  local pid=$!
  sleep 5
  import -window root "$OUT/setup-$2-${1%%_*}.png" 2>/dev/null
  kill $pid 2>/dev/null; wineserver -k 2>/dev/null; sleep 1
}
for p in connect account options menu; do setup_shot ru_RU.UTF-8 $p; done
setup_shot en_US.UTF-8 connect
ls -la "$OUT"
exit $ST
