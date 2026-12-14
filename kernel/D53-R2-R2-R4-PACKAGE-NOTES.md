# D53-R2-R2-R4 package notes — Ring-3 finalizer dispatch

## Baseline and status

- Accepted baseline: D53-R2-R2-R3, based on the supplied 2026-11-29 Fedora 45 run.
- Baseline evidence: 92/92 workspace tests; Ring-3 dependency-first constructor dispatch; inherited D45-D52 and D51 drain/idle/IRQ regressions.
- This archive: source candidate only. Do not mark R2-R2-R4 runtime-verified until `bash build-linux-l3-d53.sh` passes on Fedora 45.

## Implementation

1. `LoadedProgram` now carries an optional read-only lifecycle-manifest address and interpreter finalizer entry. Static images carry neither.
2. Successful `execve` installs the replacement image's lifecycle handoff in its existing PCB and resets the per-image exactly-once guard. Failed `execve` leaves the current image and guard unchanged.
3. The first Linux `SYS_EXIT` claims the guard and returns to the Ring-3 interpreter with `RDI=manifest` and `RSI=original exit status`. It does not call application callbacks in kernel mode.
4. The interpreter uses its own 20 KiB RW `PT_LOAD` region with a 16 KiB usable stack, validated by the loader, rather than trusting the exiting application's RSP. Its fixed finalizer entry is at interpreter runtime address `0x40001400`.
5. The interpreter traverses manifest records in reverse order (main first, then dependencies in reverse DFS post-order). For each object it calls `DT_FINI_ARRAY` entries in reverse order, skipping null and reserved `-1` entries, then calls `DT_FINI`.
6. After all callbacks return, the interpreter emits its completion marker and issues Linux `SYS_EXIT` again. The already-claimed guard sends this second request to the existing independent kernel cleanup stack.
7. The D52 versioned dependency now has both `DT_INIT`/`DT_INIT_ARRAY` and `DT_FINI`/`DT_FINI_ARRAY`. Two `R_X86_64_RELATIVE` relocations populate the dependency's init/fini array slots in its separate RW `PT_LOAD`.
8. `/D53FINI.ELF` is executed by the existing L2-B test process after the D52 version-resolution and failed-execve-preservation checks. It uses `/AERAVERS.SO`; shared marker transitions prove dependency constructors before main, then main fini-array, main `DT_FINI`, dependency fini-array and dependency `DT_FINI`. Reusing the existing process avoids exceeding the eight-PCB workload capacity.
9. Three Rust unit tests cover exactly-once claiming, guard reset on image replacement and rejection of an incomplete manifest/finalizer pair.

## Checks completed in packaging environment

- GNU `as`, `ld` and `objcopy` assembled every fixture in the D53 runner and each generated `.bin` matched its stored fixture.
- Interpreter finalizer entry resolved to ELF virtual address `0x1400`; dependency finalizer callbacks resolved to `0x1140` and `0x1160`; main callbacks resolved to `0x401400`, `0x401420` and `0x401440`.
- `bash -n build-linux-l3-d53.sh` passed.
- `python3 -m py_compile doc/mk-linux-l3-d50-disk.py doc/verify-linux-l3-d50-disk.py` passed.
- `doc/mk-linux-l3-d50-disk.py` generated a fresh sparse 512 MiB GPT/FAT32 image.
- `doc/verify-linux-l3-d50-disk.py` passed, including FAT32 chains, dependency lifecycle tags, both dependency RELATIVE relocations, main lifecycle-array pointers, interpreter-owned finalizer stack coverage and W^X checks.
- `build-linux-l3-d53.sh` retains the 92 inherited tests and explicitly requires the three new lifecycle-exit guard tests; expected workspace total is 95.
- `build-linux-l3-d53.sh` requires exactly one dependency finalizer-order success marker and exactly one interpreter finalizer-dispatch success marker, then verifies the existing L2-B process is reaped.

## Not verified here

The packaging environment does not have Cargo/Rust, rustfmt or QEMU. No Rust formatting, workspace tests, release kernel build, fresh UEFI ISO or runtime QEMU result is claimed for R2-R2-R4. The fresh GPT/FAT32 image was host-verified, but its post-QEMU persistent WRITE.TXT state is not verified here.

## Remaining lifecycle work

- Fedora 45 compile/test/release/ISO/QEMU acceptance.
- Failed-load non-execution fixture and a defined finalization fault/abort policy.
- Extension of exactly-once semantics to future interpreter re-entry and dynamic-loading reference counts.
- `exit_group`, thread-group and cancellation semantics remain outside this bounded single-process lifecycle stage.

## Fedora 45 acceptance

Run:

```bash
bash build-linux-l3-d53.sh
```

Retain the workspace test log, serial log, debugcon log and post-QEMU disk-verification output. Acceptance requires:

- 95/95 workspace tests, including all three `process::d53_lifecycle_exit_tests`.
- `AERA D53 constructor order dependency->main PASS`.
- `AERA D53 finalizer order main->dependency PASS` exactly once.
- `AERA D53 Ring-3 finalizer dispatch PASS` exactly once.
- The L2-B process's final Linux exit and successful PCB/address-space reap.
- All inherited D45-D52, D51 process drain, BSP permanent idle/IRQ wakeup and FAT32 post-QEMU checks.
