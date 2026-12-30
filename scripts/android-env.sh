# Prepare the Android build environment.
# Source this file from the Nyxser repository before Tauri Android commands:
#   source scripts/android-env.sh
#
# Existing JAVA_HOME, ANDROID_HOME, ANDROID_SDK_ROOT, and NDK_HOME are kept
# when they point at a usable install. Otherwise the script looks for a JDK
# and SDK in the usual user and system locations.

nyxser_resolve_java_home() {
  local candidate java_bin
  if [ -n "${JAVA_HOME:-}" ] && [ -x "$JAVA_HOME/bin/java" ]; then
    return 0
  fi
  if command -v java >/dev/null 2>&1; then
    java_bin="$(command -v java)"
    if command -v readlink >/dev/null 2>&1; then
      java_bin="$(readlink -f "$java_bin" 2>/dev/null || printf '%s\n' "$java_bin")"
    fi
    JAVA_HOME="$(dirname "$(dirname "$java_bin")")"
    if [ -x "$JAVA_HOME/bin/java" ]; then
      export JAVA_HOME
      return 0
    fi
  fi
  for candidate in \
    "$HOME/.local/android-jdk" \
    /usr/lib/jvm/java-17-openjdk-amd64 \
    /usr/lib/jvm/java-17-openjdk-arm64 \
    /usr/lib/jvm/temurin-17-jdk-amd64 \
    /usr/lib/jvm/temurin-17-jdk-arm64 \
    /usr/lib/jvm/java-17-openjdk \
    /Library/Java/JavaVirtualMachines/*/Contents/Home
  do
    if [ -x "$candidate/bin/java" ]; then
      JAVA_HOME="$candidate"
      export JAVA_HOME
      return 0
    fi
  done
  return 1
}

nyxser_resolve_android_home() {
  if [ -n "${ANDROID_HOME:-}" ] && [ -d "$ANDROID_HOME" ]; then
    return 0
  fi
  if [ -n "${ANDROID_SDK_ROOT:-}" ] && [ -d "$ANDROID_SDK_ROOT" ]; then
    ANDROID_HOME="$ANDROID_SDK_ROOT"
    export ANDROID_HOME
    return 0
  fi
  if [ -d "$HOME/Android/Sdk" ]; then
    ANDROID_HOME="$HOME/Android/Sdk"
    export ANDROID_HOME
    return 0
  fi
  if [ -d "$HOME/Library/Android/sdk" ]; then
    ANDROID_HOME="$HOME/Library/Android/sdk"
    export ANDROID_HOME
    return 0
  fi
  return 1
}

nyxser_resolve_ndk_home() {
  local latest
  if [ -n "${NDK_HOME:-}" ] && [ -d "$NDK_HOME" ]; then
    return 0
  fi
  if [ -d "${ANDROID_HOME:-}/ndk" ]; then
    latest="$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 -type d | sort | tail -1)"
    if [ -n "$latest" ] && [ -d "$latest" ]; then
      NDK_HOME="$latest"
      export NDK_HOME
      return 0
    fi
  fi
  return 1
}

if ! nyxser_resolve_java_home; then
  echo "No JDK was found. Set JAVA_HOME to a JDK 17 or newer install." >&2
  return 1 2>/dev/null || exit 1
fi

if ! nyxser_resolve_android_home; then
  echo "No Android SDK was found. Set ANDROID_HOME to the SDK directory." >&2
  return 1 2>/dev/null || exit 1
fi

export ANDROID_SDK_ROOT="${ANDROID_SDK_ROOT:-$ANDROID_HOME}"

if ! nyxser_resolve_ndk_home; then
  echo "No Android NDK was found. Set NDK_HOME to one installed NDK version directory." >&2
  return 1 2>/dev/null || exit 1
fi

nyxser_prepend_path() {
  if [ -d "$1" ]; then
    PATH="$1:$PATH"
  fi
}

nyxser_prepend_path "$ANDROID_HOME/platform-tools"
nyxser_prepend_path "$ANDROID_HOME/cmdline-tools/latest/bin"
nyxser_prepend_path "$JAVA_HOME/bin"
export PATH
