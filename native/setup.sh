#!/bin/sh
# Embedded in the local build; invoked only by explicit install/remove actions.
set -eu
PATH=/usr/bin:/bin:/usr/sbin:/sbin
export PATH
umask 077
cd /
[ "$(id -u)" = 0 ] && [ "$#" = 5 ] || exit 1
op=$1 owner=$2 pin=$3 expected=$4 source=$5
label=local.tetherlite.personal.session
tool=/Library/PrivilegedHelperTools/$label
plist=/Library/LaunchDaemons/$label.plist
case "$owner" in ''|0|*[!0-9]*) exit 2;; esac
case "$pin$expected" in *[!0-9a-f]*) exit 2;; esac
[ "${#pin}" = 40 ] && [ "${#expected}" = 64 ] || exit 2
if [ "$op" = install ] && [ ! -e /Library/PrivilegedHelperTools ] && [ ! -L /Library/PrivilegedHelperTools ]; then
    install -d -o root -g wheel -m 0755 /Library/PrivilegedHelperTools
fi
for parent in /Library/PrivilegedHelperTools /Library/LaunchDaemons; do
    [ -d "$parent" ] && [ ! -L "$parent" ] && [ "$(stat -f %u "$parent")" = 0 ] || exit 3
    perm=$(stat -f %Lp "$parent")
    [ $((0$perm & 022)) = 0 ] || exit 3
done
# Serialise setup; never take over a foreign installation or change an active route.
lock=/private/var/run/$label.setup
mkdir "$lock"
job="system/$label"
replacing=0
was_loaded=0
cleanup() {
    result=$?
    trap - EXIT
    trap '' HUP INT TERM
    # Do not overwrite files belonging to a job whose bootstrap actually completed.
    if [ "$replacing" = 1 ] && ! launchctl print "$job" >/dev/null 2>&1; then
        rm -f "$plist" "$tool"
        if [ -f "$lock/old-helper" ]; then mv "$lock/old-helper" "$tool"; fi
        if [ -f "$lock/old.plist" ]; then
            mv "$lock/old.plist" "$plist"
            if [ "$was_loaded" = 1 ] && [ -f "$tool" ]; then
                launchctl bootstrap system "$plist" || result=11
            fi
        fi
    fi
    rm -f "$lock/helper" "$lock/service.plist" "$lock/old-helper" "$lock/old.plist"
    rmdir "$lock"
    exit "$result"
}
trap cleanup EXIT
trap 'exit 12' HUP INT TERM
state=$(printf 'list State:/Network/Service/TetherLite/.*\n' | scutil)
case "$state" in *State:/Network/Service/TetherLite/*) exit 4;; esac
if job_info=$(launchctl print "$job" 2>/dev/null); then
    was_loaded=1
    case "$job_info" in *"state = running"*) exit 4;; esac
fi
for file in "$tool" "$plist"; do
    [ ! -L "$file" ] || exit 5
    if [ -e "$file" ]; then
        [ -f "$file" ] && [ "$(stat -f %u "$file")" = 0 ] || exit 5
    fi
done
if [ -f "$plist" ]; then
    [ "$(plutil -extract Label raw "$plist")" = "$label" ] || exit 5
    [ "$(plutil -extract ProgramArguments.0 raw "$plist")" = "$tool" ] || exit 5
    [ "$(plutil -extract ProgramArguments.1 raw "$plist")" = "$owner" ] || exit 5
elif launchctl print "$job" >/dev/null 2>&1; then
    exit 5
fi
unload() {
    if launchctl print "$job" >/dev/null 2>&1; then
        launchctl bootout "$job" >/dev/null 2>&1 || :
        for delay in 1 2; do
            if ! launchctl print "$job" >/dev/null 2>&1; then break; fi
            sleep "$delay"
        done
        if launchctl print "$job" >/dev/null 2>&1; then exit 6; fi
    fi
}
if [ "$op" = remove ]; then
    unload
    rm -f "$tool" "$plist"
    exit 0
fi
[ "$op" = install ] || exit 2
[ -f "$source" ] && [ ! -L "$source" ] || exit 8
# Copy only bytes, not user-controlled modes, ACLs, links or extended attributes.
cat "$source" > "$lock/helper"
actual=$(/usr/bin/env -i PATH=/usr/bin:/bin /usr/bin/shasum -a 256 "$lock/helper")
[ "${actual%% *}" = "$expected" ] || exit 8
cat > "$lock/service.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>$label</string>
<key>ProgramArguments</key><array><string>$tool</string><string>$owner</string><string>$pin</string></array>
<key>ThrottleInterval</key><integer>1</integer>
<key>MachServices</key><dict><key>$label</key><true/></dict>
</dict></plist>
EOF
plutil -lint "$lock/service.plist" >/dev/null
chmod 0555 "$lock/helper"
chmod 0644 "$lock/service.plist"
chown root:wheel "$lock/helper" "$lock/service.plist"
# Validate everything before stopping a previous, idle registration. Keep its
# exact bytes until the new job is loaded so a failed update can be reversed.
if [ -f "$tool" ]; then ln "$tool" "$lock/old-helper"; fi
if [ -f "$plist" ]; then ln "$plist" "$lock/old.plist"; fi
replacing=1
unload
mv -f "$lock/helper" "$tool"
mv -f "$lock/service.plist" "$plist"
launchctl bootstrap system "$plist" || exit 10
launchctl print "$job" >/dev/null
replacing=0
