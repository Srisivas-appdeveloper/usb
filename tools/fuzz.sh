#!/usr/bin/env bash
# Runs the fuzz targets in core/fuzz, each for a while, and fails if any of
# them finds an input that makes the core panic, hang, ask for absurd
# amounts of memory, or write outside the partition it was given.
#
#     tools/fuzz.sh [SECONDS_PER_TARGET] [TARGET...]
#
# Without targets, all of them run. Each starts from the seed inputs in
# core/fuzz/seeds/TARGET (written by core/fuzz/seeds/make.py) and from what
# earlier runs on this machine found (core/fuzz/corpus, not in git). That
# is tens of thousands of tiny files; BOOTPILOT_FUZZ_CORPUS names another
# folder for them, which matters on a drive that spends a megabyte on each.
# With BOOTPILOT_FUZZ_FSCK set to the path of fsck.exfat, that program
# examines every volume an operation succeeded on. An input that fails is
# kept in core/fuzz/artifacts/TARGET; run it again with
#
#     cd core/fuzz && cargo +nightly fuzz run -s none TARGET artifacts/TARGET/FILE
#
# Needs: a nightly Rust toolchain and `cargo install cargo-fuzz --locked`.
set -euo pipefail
cd "$(dirname "$0")/../core/fuzz"

corpus="${BOOTPILOT_FUZZ_CORPUS:-corpus}"
seconds="${1:-30}"
shift || true
if [[ $# -gt 0 ]]; then
    targets=("$@")
else
    mapfile -t targets < <(cargo +nightly fuzz list)
fi

# The seeds in git must be the ones the generator writes.
python3 -I seeds/make.py
if ! git diff --quiet -- seeds || [[ -n "$(git ls-files --others --exclude-standard -- seeds)" ]]; then
    echo "fuzz: core/fuzz/seeds is out of date; run core/fuzz/seeds/make.py and commit" >&2
    exit 1
fi

# The code under test is safe Rust, so the address sanitizer would only
# slow the search down. Overflow checks and debug assertions stay on.
cargo +nightly fuzz build -s none

status=0
for target in "${targets[@]}"; do
    echo
    echo "=== $target, $seconds seconds"
    mkdir -p "$corpus/$target"
    log="$(mktemp)"
    # -timeout: one input may take 10 seconds, which catches endless loops.
    # -malloc_limit_mb: one allocation may be 512 MiB, far above anything
    # a drive of the size the targets use should lead to.
    if cargo +nightly fuzz run -s none "$target" "$corpus/$target" "seeds/$target" -- \
        -max_total_time="$seconds" -timeout=10 -malloc_limit_mb=512 -max_len=2048 \
        -print_final_stats=1 > "$log" 2>&1; then
        grep -E "stat::number_of_executed_units|stat::new_units_added" "$log" || true
        echo "ok: $target"
    else
        grep -E "panicked at|ERROR|ALARM|SUMMARY|Test unit written" -A25 "$log" | head -90 || true
        echo "FAIL: $target" >&2
        status=1
    fi
    rm -f "$log"
done
exit "$status"
