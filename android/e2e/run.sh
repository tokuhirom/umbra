#!/bin/bash
# シミュレータで書いた原稿が、ファームウェアと同じ BLE スタックから仮想の BLE を通って Android の受信アプリに届くことを確かめる。
#
# 使い方: android/e2e/run.sh <受信アプリの APK> <umbra-sim> <umbra-ble-link> <Bumble を入れた Python>
# Android SDK (ANDROID_HOME) と、KVM を使える Linux が要る。
set -euo pipefail
apk=$1 sim=$2 link=$3 python=$4
here=$(cd "$(dirname "$0")" && pwd)
adb="$ANDROID_HOME/platform-tools/adb"
export PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$ANDROID_HOME/platform-tools:$PATH"

# Google のアプリが入ったものは、起動した直後の裏の仕事が重く、BLE が途切れることがある
image='system-images;android-35;default;x86_64'
(yes || true) | sdkmanager --install emulator platform-tools "$image" >/dev/null

# 新しいエミュレータで、初めから終わりまで試す
attempt() (
  set -euo pipefail
  work=$(mktemp -d)
  export ANDROID_AVD_HOME="$work/avd"
  mkdir -p "$ANDROID_AVD_HOME"
  echo no | avdmanager create avd -n umbra -k "$image" -d pixel_6 >/dev/null
  # 仮想の BLE を受け持つ netsimd も一緒に終わらせられるよう、プロセスをまとめる
  setsid "$ANDROID_HOME/emulator/emulator" -avd umbra -no-window -gpu swiftshader_indirect -no-snapshot \
    -noaudio -no-boot-anim -packet-streamer-endpoint default >"$work/emulator.log" 2>&1 &
  emulator=$!
  finish() {
    status=$?
    if [ "$status" != 0 ]; then
      tail -30 "$work/emulator.log"
      timeout 10 "$adb" logcat -d | grep -iE 'bluetooth|bt_|gatt|smp|l2c' | tail -150 || true
      timeout 10 "$adb" logcat -d -s umbra:V AndroidRuntime:E ActivityManager:W BluetoothManagerService:I | tail -80
    fi
    kill -- "-$emulator" || true
    wait "$emulator" || true
    exit "$status"
  }
  trap finish EXIT
  timeout 240 "$adb" wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'
  # 起動した直後は、Android の側で Bluetooth の準備が間に合わず、1 回では入らないことがある
  for try in 1 2 3 4 5; do
    "$adb" shell cmd bluetooth_manager enable
    if "$adb" shell cmd bluetooth_manager wait-for-state:STATE_ON; then break; fi
    [ "$try" != 5 ]
    sleep 5
  done
  "$adb" install "$apk"
  "$python" -u "$here/test.py" "$apk" "$sim" "$link" "$work"
)

# 75 は、仮想の BLE が止まって確かめられなかったとき (test.py の check_radio)。ほかの失敗ではやり直さない
for _ in 1 2 3; do
  # if や || の中で呼ぶと、set -e が効かなくなる
  set +e
  attempt
  status=$?
  set -e
  [ "$status" = 75 ] || break
done
exit "$status"
