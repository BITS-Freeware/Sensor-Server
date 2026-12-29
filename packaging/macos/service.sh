#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Lets launchd run the server from the moment the Mac starts, and start it again if it stops.
#
#   sudo packaging/macos/service.sh install /path/to/sensor-server
#   sudo packaging/macos/service.sh remove    keeps the readings
#   sudo packaging/macos/service.sh purge     deletes them too
#
# The service has a system user of its own. It can't be yours, because macOS then keeps it off the network at home, and
# no app would find it. docs/design.md says more.
set -eu
label=io.github.bits-freeware.sensor-server
program=/usr/local/bin/sensor-server
plist=/Library/LaunchDaemons/$label.plist
log=/Library/Logs/Sensor-Server.log
data="/Library/Application Support/Sensor-Server"
user=_sensor-server

case "${1-}" in
install | remove | purge) ;;
*)
    sed -n '3,7s/^# \{0,1\}//p' "$0"
    exit 1
    ;;
esac
if [ "$(id -u)" != 0 ]; then
    echo "run this with sudo"
    exit 1
fi

add_user() {
    if dscl . -read "/Users/$user" >/dev/null 2>&1; then return; fi
    number=300 # macOS keeps the numbers below 500 for system users
    while [ -n "$(dscl . -search /Users UniqueID $number)$(dscl . -search /Groups PrimaryGroupID $number)" ]; do
        number=$((number + 1))
        [ $number -lt 400 ] || { echo "there is no number left for a system user"; exit 1; }
    done
    dscl . -create "/Groups/$user" PrimaryGroupID $number
    dscl . -create "/Users/$user" UniqueID $number
    dscl . -create "/Users/$user" PrimaryGroupID $number
    dscl . -create "/Users/$user" RealName "Sensor-Server"
    dscl . -create "/Users/$user" NFSHomeDirectory /var/empty
    dscl . -create "/Users/$user" UserShell /usr/bin/false
    dscl . -create "/Users/$user" IsHidden 1
}

stop() {
    launchctl bootout "system/$label" 2>/dev/null || return 0
    # launchd answers before the program has ended, and won't take the same name again until then.
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        launchctl print "system/$label" >/dev/null 2>&1 || return 0
        sleep 1
    done
}

if [ "$1" != install ]; then
    stop
    rm -f "$plist" "$program" "$log"
    if [ "$1" = purge ]; then
        rm -rf "$data"
        dscl . -delete "/Users/$user" 2>/dev/null || true
        dscl . -delete "/Groups/$user" 2>/dev/null || true
        echo "The server and its readings are gone."
        exit
    fi
    echo "The server is gone. Its readings are still in $data."
    exit
fi

if [ ! -f "${2-}" ] || [ ! -x "$2" ]; then
    echo "say where the program is"
    exit 1
fi
stop
add_user
install -d -m 700 -o "$user" -g "$user" "$data"
install -d /usr/local/bin
install -m 755 -o root -g wheel "$2" "$program"
[ -e "$log" ] || install -m 640 -o "$user" -g admin /dev/null "$log"
rm -f "$plist"
plutil -create xml1 "$plist"
plutil -insert Label -string "$label" "$plist"
plutil -insert UserName -string "$user" "$plist"
plutil -insert ProgramArguments -array "$plist"
plutil -insert ProgramArguments.0 -string "$program" "$plist"
plutil -insert ProgramArguments.1 -string run "$plist"
plutil -insert RunAtLoad -bool true "$plist"
plutil -insert KeepAlive -bool true "$plist"
plutil -insert ProcessType -string Background "$plist"
plutil -insert Umask -integer 63 "$plist" # 077
plutil -insert StandardOutPath -string "$log" "$plist"
plutil -insert StandardErrorPath -string "$log" "$plist"
chown root:wheel "$plist"
chmod 644 "$plist"
launchctl bootstrap system "$plist"
echo "The server runs, and starts with the Mac. Its log is $log."
echo "Type its commands with sudo, such as: sudo sensor-server pair"
