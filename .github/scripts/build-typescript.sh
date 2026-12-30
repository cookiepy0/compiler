#!/usr/bin/env bash
# TypeScript adapter: npm install, tsc type-check/emit, npm pack and emitted output.
source .github/scripts/common.sh

if [ -f package-lock.json ]; then npm ci --no-audit --no-fund; else npm install --no-audit --no-fund; fi

if [ ! -x node_modules/.bin/tsc ]; then
  echo "==> Installing TypeScript compiler locally"
  npm install --no-save --no-audit --no-fund typescript
fi

echo "==> tsc"
TSC_ARGS=()
if [ -f tsconfig.json ]; then TSC_ARGS+=(-p tsconfig.json); fi
for a in ${EXTRA[@]+"${EXTRA[@]}"}; do TSC_ARGS+=("$a"); done
npx --no-install tsc "${TSC_ARGS[@]}"

echo "==> npm pack"
npm pack --pack-destination "$STAGE"
for f in "$STAGE"/*.tgz; do [ -f "$f" ] && collect "$f" "$(basename "$f")"; done

# Emit directory declared in tsconfig.json (outDir), if any.
OUTDIR="$(node -e 'try{const fs=require("fs");let s=fs.readFileSync("tsconfig.json","utf8").replace(/\/\*[\s\S]*?\*\//g,"").replace(/^\s*\/\/.*$/gm,"");const j=JSON.parse(s);process.stdout.write((j.compilerOptions&&j.compilerOptions.outDir)||"");}catch(e){}')"
if [ -n "$OUTDIR" ] && [ -d "$OUTDIR" ]; then
  collect "$OUTDIR" "compiled/$(basename "$OUTDIR")"
fi
for d in dist build; do
  if [ -d "$d" ]; then collect "$d" "build-output/$d"; fi
done

finish
