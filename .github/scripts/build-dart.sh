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

# Extra arguments can contain the mode selector (`js`); it is not a dart flag.
DART_EXTRA=()
for a in ${EXTRA[@]+"${EXTRA[@]}"}; do
  case "$a" in js|exe) ;; *) DART_EXTRA+=("$a") ;; esac
done

if extra_has "js"; then
  echo "==> dart compile js $ENTRY"
  dart compile js "$ENTRY" -O2 -o "$DIST/$NAME.js" ${DART_EXTRA[@]+"${DART_EXTRA[@]}"}
else
  echo "==> dart compile exe $ENTRY"
  dart compile exe "$ENTRY" -o "$DIST/$NAME" ${DART_EXTRA[@]+"${DART_EXTRA[@]}"}
  chmod +x "$DIST/$NAME"
fi

finish
