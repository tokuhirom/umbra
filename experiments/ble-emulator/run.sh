#!/bin/bash
set -eux
export ANDROID_AVD_HOME="$RUNNER_TEMP/avd"
cd "$(dirname "$0")"
adb="$ANDROID_HOME/platform-tools/adb"
"$ANDROID_HOME/emulator/emulator" -avd probe -no-window -gpu swiftshader_indirect -no-snapshot \
  -noaudio -no-boot-anim -packet-streamer-endpoint default >"$RUNNER_TEMP/emulator.log" 2>&1 &
emulator=$!
trap 'tail -60 "$RUNNER_TEMP/emulator.log"; timeout 10 "$adb" logcat -d -s umbra:V BluetoothManagerService:I AndroidRuntime:E | tail -60; kill $emulator' EXIT
sleep 5; kill -0 $emulator
time timeout 180 "$adb" wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'
"$adb" shell cmd bluetooth_manager enable || "$adb" shell svc bluetooth enable
"$adb" shell cmd bluetooth_manager wait-for-state:STATE_ON
"$adb" install -g "$RUNNER_TEMP/apk/probe.apk"
for p in ADVERTISE CONNECT; do "$adb" shell appops set umbra.probe BLUETOOTH_$p allow; done
"$adb" shell appops get umbra.probe
"$adb" shell dumpsys package umbra.probe | grep -A8 -i permission
"$adb" shell am instrument -w umbra.probe/.Probe &
timeout 40 "$adb" logcat -s umbra:V | tee /dev/stderr | grep -m1 advertising
time timeout 150 "$RUNNER_TEMP/venv/bin/python" central.py android-netsim
