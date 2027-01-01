#!/usr/bin/env bash
# Build the Android app, sign it, and put the APK in the repository folder.
#
#   ./scripts/build_and_sign_android.sh [aarch64|armv7|i686|x86_64|universal]
#
# The default is aarch64, which fits almost every phone. "universal" works on
# all of them, but the file is about four times as large.
#
# Environment:
#   NYXSER_KEYSTORE            Your signing key. Default: ~/.local/nyxser-android.keystore
#                              If the file does not exist, the script offers to create it.
#   NYXSER_KEYSTORE_PASS_FILE  A file with the password of the key. Without it,
#                              the script asks for the password.
set -euo pipefail

fail() {
  echo "$*" >&2
  exit 1
}

arch="${1:-aarch64}"
case "$arch" in
  aarch64) triples=(aarch64-linux-android) ;;
  armv7) triples=(armv7-linux-androideabi) ;;
  i686) triples=(i686-linux-android) ;;
  x86_64) triples=(x86_64-linux-android) ;;
  universal)
    triples=(aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android)
    ;;
  *) fail "Usage: $0 [aarch64|armv7|i686|x86_64|universal]" ;;
esac

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
keystore="${NYXSER_KEYSTORE:-$HOME/.local/nyxser-android.keystore}"
pass_file="${NYXSER_KEYSTORE_PASS_FILE:-}"
# Relative paths are meant from where the script was started.
case "$keystore" in /*) ;; *) keystore="$PWD/$keystore" ;; esac
case "$pass_file" in "" | /*) ;; *) pass_file="$PWD/$pass_file" ;; esac
cd "$repo"

if ! command -v cargo >/dev/null 2>&1 && [ -d "$HOME/.cargo/bin" ]; then
  PATH="$HOME/.cargo/bin:$PATH"
fi
command -v cargo >/dev/null 2>&1 || fail "Rust was not found. Install it from https://rustup.rs"
command -v npm >/dev/null 2>&1 || fail "Node.js was not found. Install it from https://nodejs.org"

# Finds the JDK, the Android SDK and the NDK.
source scripts/android-env.sh

apksigner=""
while IFS= read -r version; do
  if [ -x "$ANDROID_HOME/build-tools/$version/apksigner" ]; then
    apksigner="$ANDROID_HOME/build-tools/$version/apksigner"
  fi
done < <(ls "$ANDROID_HOME/build-tools" 2>/dev/null | sort -V)
[ -n "$apksigner" ] || fail "apksigner was not found. Install the Android SDK build tools."

if [ -n "$pass_file" ] && [ ! -r "$pass_file" ]; then
  fail "The password file cannot be read: $pass_file"
fi

# Before the build, so that nobody waits for it in vain.
if [ ! -f "$keystore" ]; then
  echo "There is no signing key at $keystore"
  [ -t 0 ] || fail "Set NYXSER_KEYSTORE to your key, or run the script in a terminal to create one."
  read -r -p "Create a new one there? [y/N] " answer
  case "$answer" in y | Y | yes) ;; *) fail "Nothing was built." ;; esac
  mkdir -p "$(dirname "$keystore")"
  key_args=(-genkeypair -keystore "$keystore" -storetype PKCS12 -alias nyxser
    -keyalg RSA -keysize 4096 -validity 10000 -dname "CN=Nyxser")
  if [ -n "$pass_file" ]; then
    key_args+=(-storepass:file "$pass_file")
  fi
  (umask 077 && keytool "${key_args[@]}")
  echo
  echo "Keep a copy of $keystore and of its password."
  echo "Without them, an installed Nyxser cannot be updated, only removed and installed again."
  echo
fi

if command -v rustup >/dev/null 2>&1; then
  rustup target add "${triples[@]}"
fi
if [ ! -x node_modules/.bin/tauri ]; then
  npm install
fi

build_args=(android build --apk)
if [ "$arch" != universal ]; then
  build_args+=(--target "$arch")
fi
unsigned="src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release-unsigned.apk"
rm -f "$unsigned"
npx tauri "${build_args[@]}"
[ -f "$unsigned" ] || fail "The build did not leave an APK at $unsigned"

version="$(node -p 'require("./src-tauri/tauri.conf.json").version')"
apk="$repo/nyxser-$version-$arch.apk"
sign_args=(sign --ks "$keystore" --v4-signing-enabled false --out "$apk.part")
if [ -n "$pass_file" ]; then
  sign_args+=(--ks-pass "file:$pass_file")
fi
trap 'rm -f "$apk.part"' EXIT
echo
echo "Signing with $keystore"
"$apksigner" "${sign_args[@]}" "$unsigned"
"$apksigner" verify "$apk.part"
mv -f "$apk.part" "$apk"

echo
echo "Done: $apk"
echo "Install it on a connected phone with: adb install -r \"$apk\""
