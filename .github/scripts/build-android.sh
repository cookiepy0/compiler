#!/usr/bin/env bash
# Android adapter: builds an Android Gradle project with the preinstalled Android SDK
# and publishes APK artifacts. Uses ./gradlew when present.
source .github/scripts/common.sh

SDK="${ANDROID_HOME:-${ANDROID_SDK_ROOT:-/usr/local/lib/android/sdk}}"
export ANDROID_HOME="$SDK" ANDROID_SDK_ROOT="$SDK"
if [ ! -d "$SDK" ]; then
  echo "ERROR: Android SDK not found (ANDROID_HOME/ANDROID_SDK_ROOT)" >&2
  exit 1
fi
echo "==> Android SDK: $SDK"

GRADLE=(gradle --no-daemon --console=plain)
if [ -f gradlew ]; then chmod +x gradlew; GRADLE=(./gradlew --no-daemon --console=plain); fi

TASK="assembleDebug"
if [ "$PROFILE" = "release" ]; then TASK="assembleRelease"; fi
if extra_has "assemble"; then TASK=""; fi
ARGS=(${TASK:+"$TASK"} ${EXTRA[@]+"${EXTRA[@]}"})
echo "+ ${GRADLE[*]} ${ARGS[*]}"
"${GRADLE[@]}" "${ARGS[@]}"

found=0
while IFS= read -r -d '' f; do
  rel="${f#./}"
  case "$rel" in
    */intermediates/*|*/tmp/*) continue ;;
  esac
  collect "$f" "$(basename "$f")"
  found=$((found + 1))
done < <(find . -type f -name '*.apk' ! -name '*-unaligned.apk' ! -path './.git/*' -print0 2>/dev/null | sort -z)

if [ "$found" -eq 0 ]; then
  echo "ERROR: Gradle finished but no APK was produced" >&2
  exit 1
fi
finish
