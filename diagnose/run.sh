#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Says what leaves this Mac when the same program announces itself in three ways. For a Mac that is thrown away afterward.
set -u
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
chmod 755 "$work"
sudo install -m 755 "$here/target/release/diagnose" /usr/local/bin/diagnose
sudo ifconfig feth0 create
sudo ifconfig feth1 create
sudo ifconfig feth0 peer feth1
sudo ifconfig feth1 up
sudo ifconfig feth0 inet 10.77.0.1/24 up
sleep 3
sw_vers
ifconfig feth0

trial() { # name, how to start it
    echo "::group::$1"
    sudo sh -c 'for card in en0 feth1; do tcpdump -l -n -i $card udp port 5353 >"$1.$card" 2>/dev/null & done; sleep 13; kill $(jobs -p)' sh "$work/$1" &
    sleep 1
    "$2" "$1" &
    sleep 5
    sudo python3 "$here/ask.py" feth1
    sleep 5
    for card in en0 feth1; do
        echo "--- $1: $card, packets that name the trial: $(grep -c Trial "$work/$1.$card")"
        cut -c1-230 "$work/$1.$card" | head -n 25
    done
    echo "--- $1: the library's log, where it sends or fails"
    grep -i "fail\|error\|sent out\|add_interface\|no interface" "$work/$1.log" | cut -c1-230 | sort | uniq -c | sort -rn | cut -c1-240 | head -n 30
    echo "--- $1: the library's log, in short"
    grep -v "sent out" "$work/$1.log" | cut -c1-230 | head -n 40
    echo "::endgroup::"
}
shell() { /usr/local/bin/diagnose >"$work/$1.log" 2>&1; }
daemon() {
    user=root
    [ "$1" = daemon-of-root ] || user=$(id -un)
    touch "$work/$1.log"
    chmod 666 "$work/$1.log"
    sudo tee "/Library/LaunchDaemons/$1.plist" >/dev/null <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>$1</string>
<key>UserName</key><string>$user</string>
<key>ProgramArguments</key><array><string>/usr/local/bin/diagnose</string></array>
<key>RunAtLoad</key><true/>
<key>StandardErrorPath</key><string>$work/$1.log</string>
</dict></plist>
PLIST
    sudo launchctl bootstrap system "/Library/LaunchDaemons/$1.plist"
}
trial from-a-shell shell
trial daemon-of-the-owner daemon
trial daemon-of-root daemon
echo "::group::What the system says"
sudo log show --last 3m --style compact --predicate '(eventMessage CONTAINS[c] "local network") OR (eventMessage CONTAINS "diagnose" AND subsystem BEGINSWITH "com.apple.network")' | cut -c1-300 | tail -n 40
echo "::endgroup::"
