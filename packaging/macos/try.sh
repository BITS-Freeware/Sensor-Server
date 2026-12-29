#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Installs the service, tries it, and deletes it again with every reading. It is for a Mac that is thrown away
# afterward, and uses sudo: packaging/macos/try.sh /path/to/sensor-server --yes
set -eu
[ "${2-}" = --yes ] || { echo "this deletes the readings of a server on this Mac. Add --yes to do it"; exit 1; }

service="$(dirname "$0")/service.sh"
data="$HOME/Library/Application Support/Sensor-Server"
fail() {
    echo "failed: $1"
    sudo tail -n 20 /Library/Logs/Sensor-Server.log || true
    exit 1
}
runs() {
    for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15; do
        if curl -sk -m 2 -o /dev/null https://127.0.0.1:7118/about; then return; fi
        sleep 1
    done
    fail "$1"
}

sudo "$service" install "$1"
runs "the service doesn't start"
[ "$(stat -f '%Su %Lp' "$data")" = "$(id -un) 700" ] || fail "the folder has the wrong owner, or others can look into it"

address=$(sensor-server devices add Balcony | grep -o -m 1 '/v1/in/[0-9A-Z]*')
kept=
for _ in 1 2 3 4 5 6 7 8 9 10; do
    kept=$(curl -s -m 2 "http://127.0.0.1:7119$address" -d '{"air_temperature_mdegc":21500}') && break
    sleep 1
done
echo "$kept" | grep -q '"kept":1' || fail "a device's reading isn't kept"

# The fourth column is the network interface, and 1 is the Mac itself, where an announcement helps nobody.
found=$(mktemp)
dns-sd -B _home-sensors._tcp >"$found" &
browser=$!
sleep 10
kill $browser
cat "$found"
awk '$2 == "Add" && $4 != 1 { seen = 1 } END { exit !seen }' "$found" || fail "the network doesn't see the announcement"

sudo pkill -KILL -x sensor-server
sleep 2
runs "the service doesn't come back"
sudo "$service" install "$1"
runs "the service doesn't start after an update"
sensor-server sensors | grep -q '21.5 °C' || fail "an update loses the reading"

sudo "$service" remove
[ -e "$data/sensors.db" ] || fail "removing the service deletes the readings"
! curl -sk -m 2 -o /dev/null https://127.0.0.1:7118/about || fail "the server still runs"
rm -r "$data"
echo "The service works."
