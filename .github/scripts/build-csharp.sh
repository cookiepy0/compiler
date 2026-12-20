#!/usr/bin/env bash
# C# adapter: .NET CLI publish for the first solution or project found.
source .github/scripts/common.sh

export DOTNET_CLI_TELEMETRY_OPTOUT=1 DOTNET_NOLOGO=1 DOTNET_SKIP_FIRST_TIME_EXPERIENCE=1

TARGET_PROJ=""
if [ -f "$GITHUB_WORKSPACE"/*.sln ] 2>/dev/null; then
  TARGET_PROJ="$(ls "$GITHUB_WORKSPACE"/*.sln | head -1)"
else
  TARGET_PROJ="$(find . -maxdepth 3 -type f -name '*.csproj' ! -path './.git/*' ! -name '*Test*.csproj' | sort | head -1)"
  if [ -z "$TARGET_PROJ" ]; then
    TARGET_PROJ="$(find . -maxdepth 3 -type f -name '*.csproj' ! -path './.git/*' | sort | head -1)"
  fi
fi
if [ -z "$TARGET_PROJ" ]; then
  echo "ERROR: no .sln or .csproj found for the C# adapter" >&2
  exit 1
fi
echo "==> .NET publish: $TARGET_PROJ"

ARGS=(publish "$TARGET_PROJ" -c Release --nologo -o "$STAGE/publish")
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
dotnet "${ARGS[@]}"

if [ -n "$TARGET" ]; then
  echo "Note: --target '$TARGET' is not mapped for .NET; published for the runner RID (linux-x64). Use -- -r <rid>." >&2
fi
collect "$STAGE/publish" "app"

finish
