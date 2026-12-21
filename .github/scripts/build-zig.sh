#!/usr/bin/env bash
# Zig adapter: zig build with ReleaseFast (or ReleaseSafe/Debug with --extra-arg),
# publishes zig-out/bin and zig-out/lib.
source .github/scripts/common.sh

OPT="ReleaseFast"
if extra_has "ReleaseSafe"; then OPT="ReleaseSafe"; fi
if extra_has "ReleaseSmall"; then OPT="ReleaseSmall"; fi
if extra_has "Debug"; then OPT="Debug"; fi

ARGS=(build "-Doptimize=$OPT")
if [ -n "$TARGET" ]; then
  ARGS+=("-Dtarget=$TARGET")
else
  # Do not emit runner-native (x86-64-v3) instructions; keep artifacts portable.
  ARGS+=("-Dcpu=baseline")
fi
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ zig ${ARGS[*]}"
zig "${ARGS[@]}"

if [ ! -d zig-out ]; then echo "ERROR: zig build did not create zig-out/" >&2; exit 1; fi
[ -d zig-out/bin ] && collect zig-out/bin bin
[ -d zig-out/lib ] && collect zig-out/lib lib
for d in zig-out/share zig-out/include; do [ -d "$d" ] && collect "$d" "${d#zig-out/}"; done

finish
