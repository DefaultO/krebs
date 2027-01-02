# Sourced by run.sh and tools/dist.sh on macOS and Linux: picks the V8 library and sets KREBS_V8_FEATURES to match.
# tools/v8-download.bat is the Windows side.
#
# runtime/ptrcomp needs a V8 with pointer compression and a 4 GB cage per isolate (docs/ARCHITECTURE.md 2.9). The fast
# library tools/v8-download.bat fetches is one, but it is built for Windows only. The ptrcomp prebuilts on
# denoland/rusty_v8 share one 4 GB cage among all isolates of the process, and a server with many bots runs out of it
# ("Fatal JavaScript out of memory"), so they must not be used. Elsewhere the order is:
#   1. A library built on this machine with pointer compression and a cage per isolate, at
#      target/ptrcomp/release/gn_out, the place tools/v8-ptrcomp.ps1 uses: built with runtime/ptrcomp.
#   2. RUSTY_V8_ARCHIVE, if the caller set it: KREBS_V8_FEATURES says whether that library has the cage per isolate.
#   3. Nothing: the v8 crate downloads its librusty_v8_release_<target>.a.gz from denoland/rusty_v8 once and keeps it under
#      CARGO_TARGET_DIR. No pointer compression, so a VM takes more memory and a tick a little longer than on Windows.
_krebs_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
_krebs_fast="$_krebs_root/target/ptrcomp/release/gn_out"
if [ -z "${RUSTY_V8_ARCHIVE:-}" ] && [ -f "$_krebs_fast/obj/librusty_v8.a" ]; then
    export RUSTY_V8_ARCHIVE="$_krebs_fast/obj/librusty_v8.a"
    export RUSTY_V8_SRC_BINDING_PATH="$_krebs_fast/src_binding.rs"
    KREBS_V8_FEATURES="${KREBS_V8_FEATURES---features runtime/ptrcomp}"
fi
KREBS_V8_FEATURES="${KREBS_V8_FEATURES-}"

# 3 pins what it fetches, as tools/v8-download.bat pins the library for Windows: the build stops if the archive is not
# the one with this sha256. These are the digests GitHub lists for the archives of denoland/rusty_v8 v158.1.0, the
# version in vendor/v8, and they change with it. A toolchain for another target, or a debug V8, fetches another file
# and gets no pin.
if [ -z "${RUSTY_V8_ARCHIVE:-}" ] && [ -z "${RUSTY_V8_ARCHIVE_SHA256:-}" ] && [ -z "${V8_FORCE_DEBUG:-}" ]; then
    _krebs_host="$(rustc -vV 2>/dev/null | sed -n 's/^host: //p' || true)"
    _krebs_pin=""
    case "$_krebs_host" in
        x86_64-unknown-linux-gnu) _krebs_pin=c5182b69b5530da17d086a99deb595509af439cc26cc3612713087ebd75b7894 ;;
        aarch64-unknown-linux-gnu) _krebs_pin=cba08428385cbcd7f62e0ebd47646a65656372d6e762356f7212cb0d5dfafbe7 ;;
        aarch64-apple-darwin) _krebs_pin=f122dc10a7007ed2f7473c3f99abef18d728f78b12bbc110ebf3254bd5d21985 ;;
        x86_64-apple-darwin) _krebs_pin=7df8397d1e516232b0d773368c346f9d1e242bc6819a1304391d3e565708e603 ;;
    esac
    if [ -n "$_krebs_pin" ]; then
        export RUSTY_V8_ARCHIVE_SHA256="$_krebs_pin"
    fi
    unset _krebs_host _krebs_pin
fi
unset _krebs_root _krebs_fast
