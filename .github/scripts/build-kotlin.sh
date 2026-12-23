#!/usr/bin/env bash
# Kotlin adapter: Gradle when available, otherwise kotlinc (fat JAR via -include-runtime).
source .github/scripts/common.sh

if [ -f build.gradle ] || [ -f build.gradle.kts ]; then
  GRADLE=(gradle --no-daemon --console=plain)
  if [ -f gradlew ]; then chmod +x gradlew; GRADLE=(./gradlew --no-daemon --console=plain); fi
  ARGS=(build -x test)
  ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
  "${GRADLE[@]}" "${ARGS[@]}"
  [ -d build/libs ] && collect build/libs libs
  for d in build/distributions; do [ -d "$d" ] && collect "$d" distributions; done
else
  echo "==> Kotlin / kotlinc"
  mapfile -t SRCS < <(find . -type f -name '*.kt' ! -path './.git/*' ! -path './.github/*' ! -path './build/*' | sort)
  if [ "${#SRCS[@]}" -eq 0 ]; then echo "ERROR: no Kotlin sources found" >&2; exit 1; fi
  kotlinc "${SRCS[@]}" -include-runtime -d "$DIST/${PROJECT_NAME:-app}.jar" ${EXTRA[@]+"${EXTRA[@]}"}
fi

finish
