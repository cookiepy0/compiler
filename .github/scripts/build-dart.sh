#!/usr/bin/env bash
# Dart adapter: dart pub get + dart compile exe (native AOT) or dart compile js
# when --extra-arg contains "js".
source .github/scripts/common.sh

dart pub get

ENTRY=""
for cand in bin/main.dart bin/*.dart lib/main.dart; do
  if [ -f "$cand" ]; then ENTRY="$cand"; break; fi
done
if [ -z "$ENTRY" ]; then
  echo "ERROR: no Dart entrypoint found (expected bin/main.dart, bin/*.dart or lib/main.dart)" >&2
  exit 1
fi
NAME="${PROJECT_NAME:-app}"

if extra_has "js"; then
  echo "==> dart compile js $ENTRY"
  dart compile js "$ENTRY" -O2 -o "$DIST/$NAME.js" ${EXTRA[@]+"${EXTRA[@]}"}
else
  echo "==> dart compile exe $ENTRY"
  dart compile exe "$ENTRY" -o "$DIST/$NAME" ${EXTRA[@]+"${EXTRA[@]}"}
  chmod +x "$DIST/$NAME"
fi

finish
