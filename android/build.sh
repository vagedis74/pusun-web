#!/usr/bin/env bash
# Builds the pusun-web Android app (android/) without Gradle, from the Android SDK's
# command-line tools: aapt2 (resources, manifest), javac + d8 (code), zipalign, apksigner.
#
#   android/build.sh            -> android/build/pusun-web.apk
#   android/build.sh install    -> also installs it on the phone over adb
#
# Needs a JDK (17+) and the SDK in $ANDROID_HOME (default ~/Android/Sdk) with
# "platforms;android-36" and "build-tools;36.0.0". The signing key is created on the
# first build in ~/.config/pusun-web/ (outside the repository); keep it, because an
# update must be signed with the same key.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SDK="${ANDROID_HOME:-$HOME/Android/Sdk}"
PLATFORM="$SDK/platforms/android-36/android.jar"
BT="$SDK/build-tools/36.0.0"
OUT="$HERE/build"
KEYDIR="${PUSUN_KEY_DIR:-$HOME/.config/pusun-web}"
KEYSTORE="$KEYDIR/android-release.jks"
KEYPASS_FILE="$KEYDIR/android-keystore.pass"
MIN_SDK=33
TARGET_SDK=36

for f in "$PLATFORM" "$BT/aapt2" "$BT/d8" "$BT/zipalign" "$BT/apksigner"; do
  [[ -e "$f" ]] || { echo "error: missing $f (install the SDK packages named in this script)" >&2; exit 1; }
done

rm -rf "$OUT"
mkdir -p "$OUT/res" "$OUT/classes" "$OUT/gen" "$OUT/dex"

echo "== resources"
"$BT/aapt2" compile --dir "$HERE/res" -o "$OUT/res/res.zip"
"$BT/aapt2" link -o "$OUT/base.apk" -I "$PLATFORM" \
  --manifest "$HERE/AndroidManifest.xml" \
  --min-sdk-version "$MIN_SDK" --target-sdk-version "$TARGET_SDK" \
  --java "$OUT/gen" "$OUT/res/res.zip"

echo "== compile"
find "$HERE/src" "$OUT/gen" -name '*.java' > "$OUT/sources.txt"
javac --release 17 -encoding UTF-8 -Xlint:-options -classpath "$PLATFORM" -d "$OUT/classes" @"$OUT/sources.txt"
"$BT/d8" --release --min-api "$MIN_SDK" --lib "$PLATFORM" --output "$OUT/dex" $(find "$OUT/classes" -name '*.class')

echo "== package"
cp "$OUT/base.apk" "$OUT/unsigned.apk"
(cd "$OUT/dex" && zip -q -j "$OUT/unsigned.apk" classes.dex)
"$BT/zipalign" -f -p 4 "$OUT/unsigned.apk" "$OUT/aligned.apk"

if [[ ! -f "$KEYSTORE" ]]; then
  echo "== creating signing key in $KEYSTORE"
  mkdir -p "$KEYDIR" && chmod 700 "$KEYDIR"
  ( umask 077; head -c 24 /dev/urandom | base64 | tr -d '/+=' > "$KEYPASS_FILE" )
  keytool -genkeypair -keystore "$KEYSTORE" -storepass:file "$KEYPASS_FILE" -keypass:file "$KEYPASS_FILE" \
    -alias pusun-web -keyalg RSA -keysize 3072 -validity 10000 -dname "CN=pusun-web" >/dev/null 2>&1
  chmod 600 "$KEYSTORE"
fi
"$BT/apksigner" sign --ks "$KEYSTORE" --ks-key-alias pusun-web \
  --ks-pass "file:$KEYPASS_FILE" \
  --out "$OUT/pusun-web.apk" "$OUT/aligned.apk"
"$BT/apksigner" verify "$OUT/pusun-web.apk"
echo "== built $OUT/pusun-web.apk ($(du -h "$OUT/pusun-web.apk" | cut -f1))"

if [[ "${1:-}" == "install" ]]; then
  echo "== installing"
  adb install -r "$OUT/pusun-web.apk"
fi
