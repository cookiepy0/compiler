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
if [ -n "$TARGET" ]; then
  case "$TARGET" in
    linux-arm64|linux/arm64|aarch64-unknown-linux-gnu|aarch64-linux-gnu) RID="linux-arm64" ;;
    linux-x64|linux/amd64|x86_64-unknown-linux-gnu|x86_64-linux-gnu) RID="linux-x64" ;;
    linux-musl-x64|x86_64-unknown-linux-musl|x86_64-linux-musl) RID="linux-musl-x64" ;;
    linux-musl-arm64|aarch64-unknown-linux-musl|aarch64-linux-musl) RID="linux-musl-arm64" ;;
    win-x64|x86_64-pc-windows-msvc|windows/amd64) RID="win-x64" ;;
    win-arm64|aarch64-pc-windows-msvc|windows/arm64) RID="win-arm64" ;;
    osx-arm64|aarch64-apple-darwin|darwin/arm64) RID="osx-arm64" ;;
    osx-x64|x86_64-apple-darwin|darwin/amd64) RID="osx-x64" ;;
    *) RID="$TARGET" ;;
  esac
  echo "==> .NET RID: $RID"
  ARGS+=(-r "$RID")
fi
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
dotnet "${ARGS[@]}"

collect "$STAGE/publish" "app"

finish
