# Apsis ZLab

[Run a payment in the browser](https://apsislang.org/tour/#zlab) · [Apsis compiler](https://github.com/apsislang/apsis) · [IBM host test kit](https://github.com/apsislang/apsis/blob/main/examples/zos/HOST.md)

ZLab runs the z/Architecture instructions emitted by the Apsis compiler. Bind a GOFF object, call a settlement routine, run a batch job or trace a payment through simulated CICS, VSAM and Db2. Use Hercules for an independent CPU comparison.

This experimental developer tool includes no IBM software. The binder, linkage and services are local models. Actual z/OS compatibility requires testing on a licensed host.

## First run

Use current stable Rust. The CLI and library use only the Rust standard library. The repository includes ten small binary object decks, so the first run works offline.

```sh
cargo build --locked
target/debug/zlab job examples/APSTEST.jcl
target/debug/zlab inspect examples/objects/APSXP64.obj
target/debug/zlab run examples/objects/APSXP64.obj 50000 12500 50
target/debug/zlab payment examples/objects/APSSETTL.obj 12500
```

The job should report four steps with RC 0000. The direct call returns 37450. The payment starts with CHF 500.00 on synthetic account 00042, deducts CHF 125.00 and a CHF 0.50 fee, and commits one posting. All CLI amounts use integer rappen.

## Bind and run your own code

From an [Apsis checkout](https://github.com/apsislang/apsis) with `zlab` on your PATH (install with `cargo install --path ../apsis-zlab` from that checkout).

```sh
cargo run -p apsis-cli -- build examples/86_cobol_settlement.apsis \
  --target zos-s390x --entry settle_chf --member APSSETTL \
  --emit-header --require-proof -o target/APSSETTL.obj
zlab bind target/APSSETTL.obj target/payment.zlm
zlab run target/payment.zlm 50000 12500 50
```

`bind` writes a new ZLab load member. The private `.zlm` format is for local use only. Send the original FB80 GOFF deck to the IBM binder for host tests. The CLI accepts either format for execution. Use the generated copybook, C header or DSECT to determine argument order. Unspecified slots are zero-filled. The deck does not carry a complete function signature.

## Explore transactions

From the ZLab repository, try a read-only quote, then force a rollback.

```sh
target/debug/zlab payment examples/objects/APSSETTL.obj 12500 quote
target/debug/zlab payment examples/objects/APSSETTL.obj 12500 syncpoint
```

The second command deliberately exits with status 32. The trace ends with both balances at 50000 and zero postings. Every CLI invocation starts a new region. To replay calls against the same state, keep a Rust `services::Region` and use `link` with the [APSPOST](https://github.com/apsislang/apsis/blob/main/examples/zos/apspost.cpy) or [APSQUOTE](https://github.com/apsislang/apsis/blob/main/examples/zos/apsquote.cpy) COMMAREA.

| Scenario | Expected status for 12500 | Effect |
| --- | ---: | --- |
| `post` (default) | 0 | Update both balances and insert the request |
| `quote` | 0 | Return the projected closing balance without writes |
| `stale` | 4 | Start with a stale Db2 balance and roll back the insert |
| `rewrite` | 8 | Fail the VSAM rewrite after both SQL operations |
| `duplicate` | 24 | Seed a prior request and reject its replay with SQLCODE -803 |
| `syncpoint` | 32 | Roll back all staged changes at commit |

Other statuses include 12 for invalid fields, 16 for a failed SQL operation, 20 for a failed settlement call and 28 for insufficient funds. The CLI returns the program, transaction or highest executed job step code (capped at 255). Input and execution errors print to stderr and exit 1.

## Batch jobs

```sh
target/debug/zlab job examples/bind.jcl examples/objects/APSBATCH.obj
target/debug/zlab job examples/accounts.jcl examples/objects/APSSETTL.obj
```

Pass additional objects as positional arguments. Member names come from the decks. Each job has its own in-memory libraries, step return codes and ledger. `COND` bypasses a step when the specified comparison is true. A failed parse, unresolved program or invalid control card stops the job.

## Independent instruction check

On Linux with Hercules (tested with Debian Hercules 3.13) and GNU `timeout` installed, run `cargo build` then `sh examples/hercules.sh`. This creates disposable 16 MiB guest configurations for both batch modes and all three callable interfaces. The harness loads the text, restores entry registers, captures the return registers and result, and checks them against the interpreter. No OS image or IPL is needed. Use trusted programs in the external emulator.

To inspect one image, choose a fresh directory and run the panel script there.

```sh
target/debug/zlab image examples/objects/APSXP64.obj target/guest 50000 12500 50
(cd target/guest && timeout 20 hercules -f hercules.cnf </dev/null)
target/debug/zlab compare examples/objects/APSXP64.obj target/guest/result 50000 12500 50
```

## Current scope

| Component | Implemented boundary |
| --- | --- |
| GOFF and binder | Single Apsis section, FB80 HDR/ESD/TXT/RLD/END, IBM-1047 symbol subset, entry selection, four XPLINK relocation items, map and private load member. No arbitrary multi-object linking or PDSE output. |
| CPU | Integer, branch, register and storage instructions used by the examples, bounded to 2 million instructions per call. Guest data and instructions stay in local buffers. Unsupported instructions stop execution. |
| Language Environment linkage | OS 31-bit address list, OS 64-bit list, XPLINK64 leaf descriptor, PPA checks, synthetic CELQSTRT relocation anchor and register preservation. The interpreter places 64-bit argument areas above 4 GiB. Hercules uses low storage. No LE startup code, DLL loader or condition handling. |
| JCL | Up to 256 named EXEC PGM steps, simple COND comparisons, selected DD names and generated single-member IEWL controls. Allocation attributes are descriptive. The exact APSTEST template has a dedicated card decoder with count and checksum validation. No general JES, arbitrary REXX, or LP64 C driver binding. |
| CICS | Rust models of APSQUOTE and APSPOST with 35/51-byte COMMAREAs, LINK, read/update, rewrite and syncpoint. INIT, PAYMENT and CHECKBAL are built-in sample operations. The settlement itself runs the supplied machine code. |
| VSAM and Db2 | Ordered in-memory KSDS, import/export of fixed 11-byte DISPLAY/COMP-3 rows, accounts and postings tables, keyed SELECT, unique INSERT and conditional UPDATE. No SQL parser, durability, distributed recovery or concurrency. |

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
rustup target add wasm32-unknown-unknown
cargo build --locked --lib --release --target wasm32-unknown-unknown
```

The [tour](https://github.com/apsislang/apsislang.org/blob/main/tour/zlab.mjs) uses the resulting `target/wasm32-unknown-unknown/release/apsis_zlab.wasm` as `assets/zlab.wasm`. The browser compiles a fresh deck with the Apsis compiler before calling ZLab.

Fixtures were generated from [Apsis bd57c0e](https://github.com/apsislang/apsis/tree/bd57c0e/examples/zos). Run `cargo build -p apsis-cli` in the sibling compiler checkout, then `sh examples/refresh.sh ../apsis` here to regenerate the decks and JCL. The compiler repository also provides [cross-project tests](https://github.com/apsislang/apsis/blob/main/examples/zos/zlab_test.py).

Licensed under [Apache-2.0 WITH LLVM-exception](LICENSE).
