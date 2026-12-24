#!/bin/sh
# Run from the repository root on Linux with Hercules and GNU timeout.
set -eu
bin=${ZLAB:-"$PWD/target/debug/zlab"}
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for member in APSBATCH APST64 APSSETTL APSOS64 APSXP64; do
    obj="examples/objects/$member.obj"
    if [ "$member" = APSBATCH ] || [ "$member" = APST64 ]; then set --; else set -- 50000 12500 50; fi
    dir="$tmp/$member"
    "$bin" image "$obj" "$dir" "$@"
    (cd "$dir" && timeout 20 hercules -f hercules.cnf </dev/null >log 2>&1) || { tail -50 "$dir/log"; exit 1; }
    "$bin" compare "$obj" "$dir/result" "$@" || { tail -50 "$dir/log"; exit 1; }
done
