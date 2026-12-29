#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Says whose announcement leaves this Mac when daemons of different users make one. For a Mac that is thrown away
# afterward.
set -u
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d /tmp/trial.XXXXXX)
chmod 777 "$work"
program=/usr/local/bin/diagnose
sudo install -m 755 "$here/target/release/diagnose" "$program"
sudo dscl . -create /Groups/_trial PrimaryGroupID 399
sudo dscl . -create /Users/_trial UniqueID 399
sudo dscl . -create /Users/_trial PrimaryGroupID 399
sudo dscl . -create /Users/_trial UserShell /usr/bin/false
sudo dscl . -create /Users/_trial NFSHomeDirectory /var/empty
sudo dscl . -create /Users/_trial IsHidden 1
sleep 2
sw_vers
id _trial

start() { # name, user, and the command
    name=$1 user=$2
    shift 2
    words=$(printf '<string>%s</string>' "$@")
    sudo tee "/Library/LaunchDaemons/$name.plist" >/dev/null <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>$name</string>
<key>UserName</key><string>$user</string>
<key>ProgramArguments</key><array>$words</array>
<key>RunAtLoad</key><true/>
<key>StandardErrorPath</key><string>$work/$name.log</string>
</dict></plist>
PLIST
    sudo launchctl bootstrap system "/Library/LaunchDaemons/$name.plist"
}
me=$(id -un)
sudo sh -c 'tcpdump -l -n -i en0 udp port 5353 >"$1" 2>/dev/null & sleep 16; kill $!' sh "$work/en0" &
sleep 2
start trial-root root "$program" trial-root
start trial-owner "$me" "$program" trial-owner
start trial-role _trial "$program" trial-role
start trial-daemon daemon "$program" trial-daemon
start trial-nobody nobody "$program" trial-nobody
start trial-root-then-owner root "$program" trial-root-then-owner "$(id -u)"
start trial-root-then-role root "$program" trial-root-then-role 399
start trial-sudo-to-owner root /usr/bin/sudo -u "$me" "$program" trial-sudo-to-owner
sleep 5
ps -axo user,pid,args | grep "[d]iagnose trial"
sleep 11
for name in trial-root trial-owner trial-role trial-daemon trial-nobody trial-root-then-owner trial-root-then-role trial-sudo-to-owner; do
    log="$work/$name.log"
    echo "$name: $(grep -c "SRV $name\.local" "$work/en0") announcements left, $(grep -c 'sent out.*en0' "$log") sends, $(grep -c 'Failed to send.*en0' "$log") refused"
    [ -s "$log" ] || echo "  it wrote no log"
done
