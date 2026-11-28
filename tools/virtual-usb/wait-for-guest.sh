#!/usr/bin/env bash
# Waits until the Android guest is booted and adb can run commands in it.
#
# Adapted from EtchDroid's appium-tests/scripts/wait-vm-startup.sh
# (https://github.com/etchdroid/etchdroid, GPL-3.0).
set -euo pipefail

ADB_HOST="${ADB_HOST:-localhost:5556}"
adb=(adb -s "$ADB_HOST")

adb disconnect "$ADB_HOST" > /dev/null 2>&1 || true
echo "Connecting to adb on $ADB_HOST"
for _ in {1..100}; do
    if adb connect "$ADB_HOST" | grep -q connected; then
        [[ "$("${adb[@]}" get-state 2> /dev/null)" == device ]] && break
    fi
    sleep 3
done
[[ "$("${adb[@]}" get-state 2> /dev/null)" == device ]] || { echo "No adb connection to $ADB_HOST" >&2; exit 1; }

# A freshly created Android 16 guest is unprovisioned, and its adbd is in
# trade-in mode: the connection looks healthy but every command except
# `tradeinmode` is refused. `tradeinmode evaluate` is the sanctioned way out.
if ! "${adb[@]}" shell true 2> /dev/null; then
    echo "adb shell refused: leaving trade-in mode"
    "${adb[@]}" shell tradeinmode wait-until-ready evaluate || true
    for _ in {1..40}; do
        "${adb[@]}" shell true 2> /dev/null && break
        sleep 3
    done
    "${adb[@]}" shell true 2> /dev/null || { echo "adb shell still refused" >&2; exit 1; }
fi

for _ in {1..60}; do
    [[ "$("${adb[@]}" shell getprop sys.boot_completed 2> /dev/null | tr -d '\r')" == 1 ]] && break
    sleep 3
done
[[ "$("${adb[@]}" shell getprop sys.boot_completed | tr -d '\r')" == 1 ]] || { echo "Guest did not finish booting" >&2; exit 1; }

# Mark the device set up so the setup wizard does not sit on top of the app.
"${adb[@]}" shell settings put global device_provisioned 1
"${adb[@]}" shell settings put secure user_setup_complete 1
"${adb[@]}" shell pm disable-user --user 0 org.lineageos.setupwizard || true
"${adb[@]}" shell pm set-home-activity com.android.launcher3 || true
"${adb[@]}" shell input keyevent KEYCODE_HOME

echo "Guest ready: Android $("${adb[@]}" shell getprop ro.build.version.release | tr -d '\r')" \
    "($("${adb[@]}" shell getprop ro.product.cpu.abi | tr -d '\r'))"
