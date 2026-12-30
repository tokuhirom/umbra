#!/bin/sh
# Gradle を使わずに APK を作る
set -eux
cd "$(dirname "$0")"
tools="$ANDROID_HOME/build-tools/35.0.1"
jar="$ANDROID_HOME/platforms/android-35/android.jar"
out="$RUNNER_TEMP/apk"
mkdir -p "$out/classes"
javac -source 17 -target 17 -cp "$jar" -d "$out/classes" src/umbra/probe/*.java
"$tools/d8" --min-api 31 --lib "$jar" --output "$out" "$out"/classes/umbra/probe/*.class
"$tools/aapt2" link -o "$out/raw.apk" -I "$jar" --manifest AndroidManifest.xml
(cd "$out" && zip -q raw.apk classes.dex)
"$tools/zipalign" -f 4 "$out/raw.apk" "$out/aligned.apk"
keytool -genkeypair -keystore "$out/key.jks" -storepass android -alias k -keyalg RSA -dname CN=probe
"$tools/apksigner" sign --ks "$out/key.jks" --ks-pass pass:android --out "$out/probe.apk" "$out/aligned.apk"
