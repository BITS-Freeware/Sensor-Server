#!/bin/sh
# SPDX-License-Identifier: MIT OR Apache-2.0
# Lets launchd run the server while you are logged in, and start it again if it stops.
#
#   packaging/macos/service.sh install /path/to/sensor-server
#   packaging/macos/service.sh remove
set -eu
label=io.github.bits-freeware.sensor-server
domain=gui/$(id -u)
program="$HOME/Library/Application Support/Sensor-Server/bin/sensor-server"
plist="$HOME/Library/LaunchAgents/$label.plist"
log="$HOME/Library/Logs/Sensor-Server.log"

stop() {
    launchctl bootout "$domain/$label" 2>/dev/null || return 0
    # launchd answers before the program has ended, and won't take the same name again until then.
    for _ in 1 2 3 4 5 6 7 8 9 10; do
        launchctl print "$domain/$label" >/dev/null 2>&1 || return 0
        sleep 1
    done
}

case "${1-}" in
install)
    [ -x "${2-}" ] || { echo "say where the program is"; exit 1; }
    stop
    mkdir -p "$(dirname "$program")" "$(dirname "$plist")" "$(dirname "$log")"
    chmod 700 "$HOME/Library/Application Support/Sensor-Server"
    install -m 755 "$2" "$program"
    rm -f "$plist"
    plutil -create xml1 "$plist"
    plutil -insert Label -string "$label" "$plist"
    plutil -insert ProgramArguments -array "$plist"
    plutil -insert ProgramArguments.0 -string "$program" "$plist"
    plutil -insert ProgramArguments.1 -string run "$plist"
    plutil -insert RunAtLoad -bool true "$plist"
    plutil -insert KeepAlive -bool true "$plist"
    plutil -insert ProcessType -string Background "$plist"
    plutil -insert StandardOutPath -string "$log" "$plist"
    plutil -insert StandardErrorPath -string "$log" "$plist"
    launchctl bootstrap "$domain" "$plist"
    echo "The server runs, and starts whenever you log in. Its log is $log."
    echo "For the owner's commands, put this folder in your PATH: $(dirname "$program")"
    ;;
remove)
    stop
    rm -f "$plist" "$program"
    echo "The server is gone. Its readings are still in $HOME/Library/Application Support/Sensor-Server."
    ;;
*)
    sed -n '3,6s/^# \{0,1\}//p' "$0"
    exit 1
    ;;
esac
