#!/bin/bash
set -eux
cd "$(dirname "$0")"
adb="$ANDROID_HOME/platform-tools/adb"
"$ANDROID_HOME/emulator/emulator" -avd probe -no-window -gpu swiftshader_indirect -no-snapshot \
  -noaudio -no-boot-anim -packet-streamer-endpoint default >"$RUNNER_TEMP/emulator.log" 2>&1 &
trap '"$adb" logcat -d -s umbra:V BluetoothManagerService:I AndroidRuntime:E | tail -60; tail -40 "$RUNNER_TEMP/emulator.log"; "$adb" emu kill' EXIT
time timeout 400 "$adb" wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'
"$adb" shell cmd bluetooth_manager enable || "$adb" shell svc bluetooth enable
"$adb" shell cmd bluetooth_manager wait-for-state:STATE_ON
"$adb" install -g "$RUNNER_TEMP/apk/probe.apk"
"$adb" shell am instrument -w umbra.probe/.Probe &
sleep 5
find / -name 'netsim*.ini' 2>/dev/null | xargs -r tail -n +1 || true
time timeout 400 "$RUNNER_TEMP/venv/bin/python" central.py android-netsim
