#!/usr/bin/env bash
# Ruby adapter: Bundler install, then `gem build` when a gemspec exists,
# otherwise a tar.gz bundle of the app with vendored gems.
source .github/scripts/common.sh

if [ -f Gemfile ]; then
  bundle config set --local path 'vendor/bundle'
  bundle install --jobs "$(nproc)" --retry 2
fi

SPEC="$(find . -maxdepth 2 -type f -name '*.gemspec' ! -path './.git/*' | sort | head -1)"
if [ -n "$SPEC" ]; then
  echo "==> gem build $SPEC"
  mkdir -p "$STAGE/gem"
  gem build "$SPEC" --output "$STAGE/gem/$(basename "${SPEC%.gemspec}").gem"
  for f in "$STAGE/gem"/*.gem; do collect "$f" "$(basename "$f")"; done
else
  echo "==> Packaging Ruby application"
  tar_workspace "${PROJECT_NAME:-app}-ruby.tar.gz"
fi

finish
