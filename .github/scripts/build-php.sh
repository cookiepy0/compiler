#!/usr/bin/env bash
# PHP adapter: Composer install (no dev dependencies) and a deployable tar.gz
# containing the application sources and vendor/.
source .github/scripts/common.sh

if ! composer --version >/dev/null 2>&1; then
  echo "ERROR: composer is not installed" >&2
  exit 1
fi
if [ -f composer.lock ]; then
  composer install --no-dev --no-interaction --prefer-dist --optimize-autoloader --no-progress --no-scripts
else
  composer update --no-dev --no-interaction --prefer-dist --optimize-autoloader --no-progress --no-scripts
fi

# Run Composer scripts explicitly only when requested (they may be arbitrary code).
if extra_has "scripts"; then composer run-script post-autoload-dump --no-dev || true; fi

echo "==> Packaging PHP application"
tar_workspace "${PROJECT_NAME:-app}-php.tar.gz"
if [ -f composer.json ]; then cp -f composer.json "$DIST/composer.json"; [ -f composer.lock ] && cp -f composer.lock "$DIST/composer.lock"; fi

finish
