#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Lets launchd run the server from the moment the Mac starts, as you, and start it again if it stops.
#
#   sudo packaging/macos/service.sh install /path/to/sensor-server
#   sudo packaging/macos/service.sh remove
#
# It is a daemon and not an agent, because macOS keeps an agent off the local network until somebody answers a prompt
# on the screen, and an agent stops when you log out.
set -eu
label=io.github.bits-freeware.sensor-server
program=/usr/local/bin/sensor-server
plist=/Library/LaunchDaemons/$label.plist
log=/Library/Logs/Sensor-Server.log

case "${1-}" in
install | remove) ;;
*)
    sed -n '3,6s/^# \{0,1\}//p' "$0"
    exit 1
    ;;
esac
user=${SUDO_USER-}
if [ "$(id -u)" != 0 ] || [ -z "$user" ] || [ "$user" = root ]; then
    echo "run this with sudo, from the user who owns the readings"
    exit 1
fi
home=$(dscl . -read "/Users/$user" NFSHomeDirectory | sed 's/^NFSHomeDirectory: *//')
data="$home/Library/Application Support/Sensor-Server"

stop() {
    launchctl bootout "system/$label" 2>/dev/null || return 0
    # launchd answers before the program has ended, and won't take the same name again until then.
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        launchctl print "system/$label" >/dev/null 2>&1 || return 0
        sleep 1
    done
}

if [ "$1" = remove ]; then
    stop
    rm -f "$plist" "$program" "$log"
    echo "The server is gone. Its readings are still in $data."
    exit
fi

if [ ! -f "${2-}" ] || [ ! -x "$2" ]; then
    echo "say where the program is"
    exit 1
fi
stop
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
plutil -insert ProgramArguments.2 -string --data "$plist"
plutil -insert ProgramArguments.3 -string "$data" "$plist"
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
echo "Type the owner's commands as $user, without sudo, such as: sensor-server pair"
