#!/bin/bash
# シミュレータで書いた原稿が、仮想の BLE を通って Android の受信アプリに届くことを確かめる。
#
# 使い方: android/e2e/run.sh <受信アプリの APK> <umbra-sim> <Bumble を入れた Python>
# Android SDK (ANDROID_HOME) と、KVM を使える Linux が要る。
set -euo pipefail
apk=$1 sim=$2 python=$3
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
export ANDROID_AVD_HOME="$work/avd"
mkdir -p "$ANDROID_AVD_HOME"
adb="$ANDROID_HOME/platform-tools/adb"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"

image='system-images;android-35;google_apis;x86_64'
(yes || true) | sdkmanager --install emulator platform-tools "$image" >/dev/null
echo no | avdmanager create avd -n umbra -k "$image" -d pixel_6 >/dev/null
"$ANDROID_HOME/emulator/emulator" -avd umbra -no-window -gpu swiftshader_indirect -no-snapshot \
  -noaudio -no-boot-anim -packet-streamer-endpoint default >"$work/emulator.log" 2>&1 &
emulator=$!
finish() {
  status=$?
  if [ "$status" != 0 ]; then
    tail -30 "$work/emulator.log"
    timeout 10 "$adb" logcat -d -s umbra:V AndroidRuntime:E ActivityManager:W BluetoothManagerService:I | tail -80
  fi
  kill "$emulator" || true
  wait "$emulator" || true
  exit "$status"
}
trap finish EXIT
timeout 240 "$adb" wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'
"$adb" shell cmd bluetooth_manager enable
"$adb" shell cmd bluetooth_manager wait-for-state:STATE_ON
"$adb" install "$apk"
"$python" -u "$here/test.py" "$apk" "$sim" "$work"
