#!/usr/bin/env bash
# Fails if the release APK is over the 15 MB budget.
# Usage: tools/check_apk_size.sh [path/to/app-release.apk]
set -euo pipefail
cd "$(dirname "$0")/.."

apk="${1:-app/build/app/outputs/flutter-apk/app-release.apk}"
limit=$((15 * 1000 * 1000))

if [ ! -f "$apk" ]; then
    echo "apk size: $apk not found; build it first" >&2
    exit 1
fi
size=$(wc -c <"$apk" | tr -d ' ')
echo "apk size: $size bytes (limit $limit)"
if [ "$size" -gt "$limit" ]; then
    echo "apk size: over budget" >&2
    exit 1
fi
