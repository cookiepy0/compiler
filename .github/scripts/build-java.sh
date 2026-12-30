#!/usr/bin/env bash
# Java adapter: Maven (pom.xml) or Gradle (build.gradle / build.gradle.kts).
# Produces JARs (and WARs when present).
source .github/scripts/common.sh

collect_jars() {
  local dir="$1"
  [ -d "$dir" ] || return 0
  while IFS= read -r -d '' f; do
    base="$(basename "$f")"
    case "$base" in
      *-sources.jar|*-javadoc.jar|*-tests.jar|original-*.jar|*-plain.jar) continue ;;
    esac
    collect "$f" "$base"
  done < <(find "$dir" -maxdepth 3 -type f \( -name '*.jar' -o -name '*.war' \) -print0 2>/dev/null)
}

if [ -f pom.xml ]; then
  echo "==> Java / Maven"
  MVN=(mvn -B -DskipTests -Dstyle.color=never)
  if [ -f mvnw ]; then chmod +x mvnw; MVN=(./mvnw -B -DskipTests -Dstyle.color=never); fi
  ARGS=(package)
  ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
  "${MVN[@]}" "${ARGS[@]}"
  collect_jars target
elif [ -f build.gradle ] || [ -f build.gradle.kts ]; then
  echo "==> Java / Gradle"
  GRADLE=(gradle --no-daemon --console=plain)
  if [ -f gradlew ]; then chmod +x gradlew; GRADLE=(./gradlew --no-daemon --console=plain); fi
  ARGS=(build -x test)
  ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
  "${GRADLE[@]}" "${ARGS[@]}"
  collect_jars build/libs
  if [ -d build/distributions ]; then
    collect build/distributions distributions
  fi
else
  echo "ERROR: no pom.xml, build.gradle or build.gradle.kts found for the Java adapter" >&2
  exit 1
fi

finish
