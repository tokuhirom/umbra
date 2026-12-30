#!/bin/sh
# エミュレータ、仮想デバイス、Bumble を用意する
set -eux
export ANDROID_AVD_HOME="$RUNNER_TEMP/avd"
mkdir -p "$ANDROID_AVD_HOME"
echo 'KERNEL=="kvm", GROUP="kvm", MODE="0666", OPTIONS+="static_node=kvm"' | sudo tee /etc/udev/rules.d/99-kvm4all.rules
sudo udevadm control --reload-rules
sudo udevadm trigger --name-match=kvm
PATH="$ANDROID_HOME/cmdline-tools/latest/bin:$PATH"
image='system-images;android-35;google_apis;x86_64'
(yes || true) | sdkmanager --install emulator "$image" >/dev/null
echo no | avdmanager create avd -n probe -k "$image" -d pixel_6
"$ANDROID_HOME/emulator/emulator" -version | head -1
python3 -m venv "$RUNNER_TEMP/venv"
"$RUNNER_TEMP/venv/bin/pip" -q install 'bumble[android]==0.0.236'
