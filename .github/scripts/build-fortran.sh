#!/usr/bin/env bash
# Fortran adapter: compiles .f90/.f95 sources with gfortran into one executable.
source .github/scripts/common.sh

if ! command -v gfortran >/dev/null 2>&1; then
  echo "ERROR: gfortran is not installed (run setup.sh fortran)" >&2
  exit 1
fi
echo "==> $(gfortran --version | head -1)"

mapfile -d '' SOURCES < <(find . -type f \( -name '*.f90' -o -name '*.f95' \) ! -path './.git/*' ! -path './build/*' -print0 | sort -z)
if [ "${#SOURCES[@]}" -eq 0 ]; then
  echo "ERROR: no Fortran source found for the Fortran adapter" >&2
  exit 1
fi

NAME="${PROJECT_NAME:-app}"
ARGS=(-O2 -o "$STAGE/$NAME" "${SOURCES[@]}")
ARGS+=(${EXTRA[@]+"${EXTRA[@]}"})
echo "+ gfortran ${ARGS[*]}"
gfortran "${ARGS[@]}"
collect "$STAGE/$NAME" "$NAME"
finish
