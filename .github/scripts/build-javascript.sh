#!/usr/bin/env bash
# JavaScript adapter: Node.js + npm. Installs deps, runs `npm run build` when defined,
# and publishes the `npm pack` tarball plus any build output directory.
source .github/scripts/common.sh

if [ -f package-lock.json ]; then npm ci --no-audit --no-fund; else npm install --no-audit --no-fund; fi

echo "==> npm run build (if defined)"
npm run build --if-present

echo "==> npm pack"
npm pack --pack-destination "$STAGE"
for f in "$STAGE"/*.tgz; do [ -f "$f" ] && collect "$f" "$(basename "$f")"; done

if extra_has "--no-build"; then :; fi
for d in dist build; do
  if [ -d "$d" ]; then collect "$d" "build-output/$d"; fi
done

finish
