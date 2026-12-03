#!/usr/bin/env bash
# Runs inside the Wine container: installs the real Windows exe against the
# real server, checks service, guardian repair, uninstall. Exit 0 = all ok.
set -u
S=http://server:8300
AUTH="Authorization: Bearer e2e-admin-token"
api() { curl -s -X "$1" "$S/admin/api/$2" -H "$AUTH" -H 'Content-Type: application/json' ${3:+-d "$3"}; }
fails=0
ok()   { echo "  ok   $1"; }
bad()  { echo "  FAIL $1"; fails=$((fails+1)); }
export DISPLAY=:99
Xvfb :99 -screen 0 1280x800x24 >/dev/null 2>&1 &
sleep 2
export BLOCKER_ASSUME_ADMIN=1
W="wine C:\blocker.exe"
cp /out/blocker.exe /wine/drive_c/blocker.exe

until curl -s $S/health | grep -q ok; do sleep 1; done
CHILD=$(api POST children '{"name":"Ana"}' | jq -r .id)
CODE=$(api POST pairing "{\"child_id\":$CHILD,\"device_name\":\"Wine PC\"}" | jq -r .code)
echo "child=$CHILD code=$CODE"

echo "== install =="
$W install --server $S --code "$CODE" > /tmp/install.txt 2>&1; rc=$?
tr -d '\r' < /tmp/install.txt | grep -v fixme
[ $rc = 0 ] && ok "install exit code 0" || bad "install exit code $rc"

echo "== verify =="
$W verify 2>&1 | tr -d '\r' | grep -v fixme | tee /tmp/verify.txt

echo "== server sees the PC =="
online=no
for i in $(seq 1 40); do
  if api GET status | jq -e ".children[] | select(.id==$CHILD) | .devices[0].online" | grep -q true; then online=yes; break; fi
  sleep 1
done
[ $online = yes ] && ok "device online via the Windows service" || bad "device online via the Windows service"
api GET status | jq -c ".children[] | select(.id==$CHILD) | .devices"

echo "== guardian repairs a disabled service =="
wine reg add 'HKLM\SYSTEM\CurrentControlSet\Services\BlockerAgent' /v Start /t REG_DWORD /d 4 /f >/dev/null 2>&1
$W guardian >/dev/null 2>&1
start=$(wine reg query 'HKLM\SYSTEM\CurrentControlSet\Services\BlockerAgent' /v Start 2>/dev/null | tr -d '\r' | grep -o '0x[0-9a-f]*')
[ "$start" = "0x2" ] && ok "guardian restored Start=2" || bad "guardian restored Start (got $start)"
alert=no
for i in $(seq 1 40); do
  if api GET 'events?alerts=1' | jq -e '.events[] | select(.type=="tamper_guardian_repaired")' >/dev/null; then alert=yes; break; fi
  sleep 1
done
[ $alert = yes ] && ok "guardian repair reached the parent as an alert" || bad "guardian repair alert"

echo "== agent log =="
cat /wine/drive_c/ProgramData/Blocker/agent.log 2>/dev/null | tail -8

echo "== uninstall =="
$W uninstall 2>&1 | tr -d '\r' | grep -v fixme
api GET "events?child_id=$CHILD" | jq -e '.events[] | select(.type=="agent_uninstalled")' >/dev/null && ok "server logged a planned uninstall" || bad "agent_uninstalled event"
api GET "events?child_id=$CHILD" | jq -e '.events[] | select(.type=="tamper_service_stopped")' >/dev/null && bad "uninstall raised a tamper alert" || ok "no tamper alert for the uninstall"
[ -e "/wine/drive_c/Program Files/Blocker/blocker.exe" ] && bad "files removed" || ok "files removed"

echo "wine-install: $fails failure(s)"
exit $fails
