# D53-R2-R2-R3 package notes — Ring-3 constructor dispatch

## Baseline and status

- Accepted baseline: D53-R2-R2-R2, based on the supplied 2026-11-29 Fedora 45 run.
- Baseline evidence: 92/92 workspace tests and inherited four-vCPU QEMU regressions passed; the read-only lifecycle manifest was published and consumed by the interpreter.
- This archive: source candidate only. Do not mark R2-R2-R3 runtime-verified until `bash build-linux-l3-d53.sh` passes on Fedora 45.

## Implementation

1. The Ring-3 interpreter validates the existing manifest header/main-last contract, then walks records in dependency DFS post-order with the main executable last.
2. For each record, it calls direct `DT_INIT` first and then calls non-null/non-`-1` `DT_INIT_ARRAY` entries in forward order.
3. The interpreter checks each array count against 256 and rejects a nonzero count with a null array pointer.
4. All callback execution remains in Ring 3. The kernel only parses, validates relocated targets and publishes the read-only/NX manifest.
5. The D52 positive fixture adds a dependency `DT_INIT`, a dependency init-array entry with a D48 `R_X86_64_RELATIVE` relocation, and a main-object init-array entry. The callbacks prove dependency direct-init then dependency array then main array through a shared marker (`0 -> 1 -> 0x11 -> 0x22`). The main entry refuses to continue unless the final marker is `0x22`.
6. The dependency init-array slot resides in a separate RW `PT_LOAD`; executable code and dynamic metadata remain RX/read-only, preserving W^X. The dependency fixture grows to 16 KiB and occupies FAT32 clusters 28–31. The host disk verifier checks the FAT chain, dynamic tags, RELATIVE relocation and array pointer.

## Checks completed in packaging environment

- GNU `as`, `ld`, `objcopy` assembled the modified interpreter and D52 main/dependency fixtures.
- The modified interpreter fixture is 585 bytes; D52 main fixture code is 1056 bytes; D52 dependency fixture code is 320 bytes.
- `bash -n build-linux-l3-d53.sh` passed.
- `python3 -m py_compile` passed for the disk generator and verifier.
- `doc/mk-linux-l3-d50-disk.py` generated a fresh sparse 512 MiB GPT/FAT32 image.
- `doc/verify-linux-l3-d50-disk.py` passed, including the D53 direct-init/init-array metadata and W^X segment checks.
- Assembly disassembly confirmed the interpreter dispatch loop and stack-alignment sequence.

## Not verified here

The packaging environment does not have Cargo/Rust, rustfmt or QEMU. No Rust compilation, formatting check, workspace tests, release kernel build, fresh UEFI ISO or runtime QEMU result is claimed for R2-R2-R3. Expected workspace test count remains 92 unless further Rust tests are added.

## Remaining lifecycle work

- Process-owned lifecycle state and exactly-once semantics across interpreter re-entry/future dynamic loading.
- Reverse-order `DT_FINI_ARRAY` and `DT_FINI` execution on normal process exit.
- Guest fixtures proving finalizer order and failed-load non-execution.

## Fedora 45 acceptance

Run:

```bash
bash build-linux-l3-d53.sh
```

Retain the workspace test log, serial log, debugcon log, and post-QEMU disk-verification output. Acceptance requires both:

- `[LINUX-ABI] PASS` records showing the dependency has `init=true, init_array=1` and the main object has `init_array=1`.
- `AERA D53 lifecycle manifest handoff PASS`
- `AERA D53 Ring-3 constructor dispatch PASS`
- `AERA D53 constructor order dependency->main PASS`

The second marker is emitted by the D52 main executable only after it observes the expected shared-marker state, so it proves the constructors actually ran in the intended order rather than merely proving the interpreter reached a logging statement.
