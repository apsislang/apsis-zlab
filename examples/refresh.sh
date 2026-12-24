#!/bin/sh
# Regenerate all decks from a local Apsis checkout. Run from the ZLab root.
set -eu
apsis=${1:-../apsis}
cli="$apsis/target/debug/apsis"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
python3 "$apsis/examples/zos/smoke.py" "$tmp/suite" --build-only "$cli"
python3 "$apsis/examples/zos/host_kit.py" --apsis "$cli" --out "$tmp/kit"
for name in APSBATCH APSBITS APSDIV APSMONTH APSOS64 APSRECON APSSETTL APSTOOBG APSXP64; do
    cp "$tmp/suite/$name.obj" examples/objects/
done
for bits in 31 64; do
    if [ "$bits" = 31 ]; then name=APSBATCH; else name=APST64; fi
    "$cli" build "$apsis/examples/88_zos_reconcile.apsis" --target zos-s390x \
        --amode "$bits" --member "$name" --zos-hlq USER.APSIS --require-proof -o "$tmp/$name.obj"
done
cp "$tmp/APST64.obj" examples/objects/
cp "$tmp/APSBATCH.obj.jcl" examples/bind.jcl
cp "$tmp/kit/APSTEST.jcl" examples/
cp "$apsis/examples/cobol/accounts.jcl" examples/
cp "$apsis/examples/zos/batch.jcl.in" src/
