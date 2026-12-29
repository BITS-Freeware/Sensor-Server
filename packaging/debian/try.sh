#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Installs the package, tries the service, and purges it again, which deletes every reading. It is for a machine that is
# thrown away afterward, needs systemd, and runs as root: packaging/debian/try.sh FILE.deb --yes
set -eu
[ "${2-}" = --yes ] || { echo "this deletes /var/lib/sensor-server. Add --yes to do it"; exit 1; }

data=/var/lib/sensor-server
fail() {
    echo "failed: $1"
    journalctl -u sensor-server -n 20 --no-pager -o cat
    exit 1
}
runs() {
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        if curl -sk -m 2 -o /dev/null https://127.0.0.1:7118/about; then return; fi
        sleep 1
    done
    fail "$1"
}

dpkg -i "$1"
systemctl restart sensor-server
runs "the service doesn't start"
[ "$(stat -c '%U %a' $data)" = "sensor-server 700" ] || fail "others can look into $data"

address=$(sensor-server devices add Balcony | grep -o -m 1 '/v1/in/[0-9A-Z]*')
kept=
for _ in 1 2 3 4 5 6 7 8 9 10; do
    kept=$(curl -s -m 2 "http://127.0.0.1:7119$address" -d '{"air_temperature_mdegc":21500}') && break
    sleep 1
done
echo "$kept" | grep -q '"kept":1' || fail "a device's reading isn't kept"
sensor-server sensors | grep -q '21.5 °C' || fail "the owner's command doesn't show the reading"

systemctl kill -s KILL sensor-server
sleep 6
runs "the service doesn't come back"

systemctl stop sensor-server
rm -f $data/sensors.db*
sensor-server settings >/dev/null
systemctl start sensor-server
runs "an administrator's first command locks the service out"

systemctl stop sensor-server
dpkg -r sensor-server
[ -e $data/sensors.db ] || fail "a plain removal deletes the readings"
dpkg -P sensor-server
[ ! -e $data ] || fail "a purge leaves the readings"
echo "The package works."
