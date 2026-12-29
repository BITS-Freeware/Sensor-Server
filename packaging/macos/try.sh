#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Installs the service, tries it, and deletes it again with every reading. It is for a Mac that is thrown away
# afterward, and uses sudo: packaging/macos/try.sh /path/to/sensor-server --yes
set -eu
[ "${2-}" = --yes ] || { echo "this deletes the readings of a server on this Mac. Add --yes to do it"; exit 1; }

service="$(dirname "$0")/service.sh"
data="/Library/Application Support/Sensor-Server"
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
[ "$(stat -f '%Su %Lp' "$data")" = "_sensor-server 700" ] || fail "the folder has the wrong owner, or others can look into it"

sensor-server sensors 2>&1 | grep -q "begin the command with sudo" || fail "another user gets no hint, or sees the readings"
address=$(sudo sensor-server devices add Balcony | grep -o -m 1 '/v1/in/[0-9A-Z]*')
kept=
for _ in 1 2 3 4 5 6 7 8 9 10; do
    kept=$(curl -s -m 2 "http://127.0.0.1:7119$address" -d '{"air_temperature_mdegc":21500}') && break
    sleep 1
done
echo "$kept" | grep -q '"kept":1' || fail "a device's reading isn't kept"

# The server announces itself as it starts. Read what leaves for the network then: dns-sd on the same Mac would also find
# a server that macOS keeps off the network.
interface=$(route -n get default | awk '$1 == "interface:" { print $2 }')
seen=$(mktemp)
# shellcheck disable=SC2016 # the inner shell fills these in
sudo sh -c 'tcpdump -l -n -vv -i "$1" udp port 5353 & sleep 12; kill $!' sh "$interface" >"$seen" &
watcher=$!
sleep 2
sudo launchctl kickstart -k system/io.github.bits-freeware.sensor-server
wait $watcher || true
grep -q 'SRV home-sensors-[0-9a-f]*\.local\.:7118' "$seen" || {
    ifconfig "$interface"
    tail -n 60 "$seen"
    sudo log show --last 3m --style compact --predicate 'eventMessage CONTAINS[c] "local network"' | tail -n 20
    fail "no announcement leaves for the network on $interface"
}

sudo pkill -KILL -x sensor-server
sleep 2
runs "the service doesn't come back"
sudo "$service" install "$1"
runs "the service doesn't start after an update"
sudo sensor-server sensors | grep -q '21.5 °C' || fail "an update loses the reading"

sudo "$service" remove
sudo test -e "$data/sensors.db" || fail "removing the service deletes the readings"
! curl -sk -m 2 -o /dev/null https://127.0.0.1:7118/about || fail "the server still runs"
sudo "$service" purge
[ ! -e "$data" ] || fail "purging leaves the readings"
! id _sensor-server 2>/dev/null || fail "purging leaves the user"
echo "The service works."
