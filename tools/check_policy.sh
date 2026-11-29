#!/usr/bin/env bash
# Fails if the repository breaks one of BootPilot's standing rules:
#   * no Play Services, Firebase, crash reporters or analytics SDKs;
#   * only F-Droid-acceptable Gradle repositories;
#   * the core crates stay free of flutter_rust_bridge.
# Run from anywhere: tools/check_policy.sh
set -euo pipefail
cd "$(dirname "$0")/.."

status=0
fail() {
    echo "policy: $1" >&2
    status=1
}

forbidden='com\.google\.android\.gms|com\.google\.firebase|play-services|firebase|crashlytics|sentry|bugsnag|amplitude|mixpanel|appcenter'
if matches=$(grep -rniE "$forbidden" \
    app/pubspec.yaml app/pubspec.lock app/android core/Cargo.toml core/Cargo.lock core/crates \
    --include='*.yaml' --include='*.lock' --include='*.kts' --include='*.gradle' \
    --include='*.xml' --include='*.kt' --include='*.toml' --include='*.properties' \
    --exclude='._*' --exclude-dir=build --exclude-dir=.gradle --exclude-dir=target); then
    fail "proprietary or telemetry dependency referenced:"$'\n'"$matches"
fi

if matches=$(grep -rnE 'jcenter\(\)|jitpack' app/android \
    --include='*.kts' --include='*.gradle' --exclude='._*' --exclude-dir=build --exclude-dir=.gradle); then
    fail "Gradle repository not accepted by F-Droid:"$'\n'"$matches"
fi

for crate in usbio disk ventoy download catalog plan jobs; do
    if grep -q 'flutter_rust_bridge' "core/crates/$crate/Cargo.toml" ||
        grep -rq --include='*.rs' --exclude='._*' 'flutter_rust_bridge' "core/crates/$crate/src"; then
        fail "core crate '$crate' depends on flutter_rust_bridge; only crates/api may"
    fi
done

if ! head -n 2 LICENSE | grep -q 'GNU GENERAL PUBLIC LICENSE'; then
    fail "LICENSE is not the GNU GPL"
fi

[ "$status" -eq 0 ] && echo "policy: ok"
exit "$status"
