# Prepare the desktop build environment.
# Source this file from the Nyxser repository:
#   source scripts/build-env.sh
#
# If the system already provides WebKitGTK development files, this script
# leaves pkg-config and the linker unchanged. If those files are missing and
# a local sysroot exists, the script points the build at that sysroot.
#
# Override the sysroot with NYXSER_SYSROOT. The default local sysroot is
# $HOME/.local/tauri-sysroot.

nyxser_system_has_webkit() {
  env -u PKG_CONFIG_PATH -u PKG_CONFIG_SYSROOT_DIR pkg-config --exists webkit2gtk-4.1
}

nyxser_multiarch() {
  if command -v dpkg-architecture >/dev/null 2>&1; then
    dpkg-architecture -qDEB_HOST_MULTIARCH
  elif command -v gcc >/dev/null 2>&1; then
    gcc -print-multiarch 2>/dev/null || true
  fi
}

nyxser_repair_sysroot_links() {
  local sysroot="$1"
  local multiarch link target base dir
  multiarch="$(nyxser_multiarch)"
  [ -d "$sysroot" ] || return 0
  while IFS= read -r -d '' link; do
    target="$(readlink "$link")"
    base="$(basename "$target")"
    for dir in \
      ${multiarch:+/usr/lib/$multiarch} \
      ${multiarch:+/lib/$multiarch} \
      /usr/lib \
      /usr/lib64 \
      /lib
    do
      if [ -e "$dir/$base" ]; then
        ln -sfn "$dir/$base" "$link"
        break
      fi
    done
  done < <(find "$sysroot" -xtype l -name '*.so*' -print0)
}

if nyxser_system_has_webkit; then
  return 0 2>/dev/null || exit 0
fi

NYXSER_SYSROOT="${NYXSER_SYSROOT:-$HOME/.local/tauri-sysroot}"
if [ ! -d "$NYXSER_SYSROOT" ]; then
  echo "webkit2gtk-4.1 development files were not found." >&2
  echo "Install the WebKitGTK development packages for this system, then build again." >&2
  return 1 2>/dev/null || exit 1
fi

nyxser_repair_sysroot_links "$NYXSER_SYSROOT"

multiarch="$(nyxser_multiarch)"
pkg_paths="$NYXSER_SYSROOT/usr/lib/pkgconfig:$NYXSER_SYSROOT/usr/share/pkgconfig"
lib_paths="$NYXSER_SYSROOT/usr/lib"
if [ -n "$multiarch" ]; then
  pkg_paths="$NYXSER_SYSROOT/usr/lib/$multiarch/pkgconfig:$pkg_paths"
  lib_paths="$NYXSER_SYSROOT/usr/lib/$multiarch:$lib_paths"
fi

export NYXSER_SYSROOT
export PKG_CONFIG_SYSROOT_DIR="$NYXSER_SYSROOT"
export PKG_CONFIG_PATH="$pkg_paths${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
export LIBRARY_PATH="$lib_paths${LIBRARY_PATH:+:$LIBRARY_PATH}"
