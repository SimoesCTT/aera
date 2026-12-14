# AERA D54 — Ring-3 lifecycle finalizer hardening

## Baseline

This package is based on D53-R2-R2-R4, accepted from the supplied Fedora 45
run on 2026-11-29: 95/95 workspace tests, dependency-before-main constructor
ordering, main-before-dependency finalizer ordering, interpreter dispatch
completion, L2-B process reaping and inherited D45-D52/D51 regressions.

## D54 source changes

- Per-process lifecycle state now records three protected page ranges: the
  read-only manifest, interpreter finalizer code page and dedicated 16-KiB
  finalizer stack.
- `munmap` and `mprotect` reject rounded ranges that overlap protected pages,
  returning `-EINVAL` without modifying page tables.
- The fixed interpreter handoff is validated before deriving protected ranges:
  base `0x40000000`, finalizer entry `+0x1400`, stack `+0x4000..+0x8000`, and
  page-aligned user manifest.
- Synchronous CPL3 exceptions during active finalization are logged and
  redirected to the existing process-exit cleanup trampoline. NMI, double
  fault and machine check are deliberately not treated as recoverable process
  faults.
- The D53FINI guest fixture attempts to `mprotect` the finalizer text page,
  `munmap` the finalizer stack and manifest, and `mprotect` the stack. All
  requests must return `-EINVAL`; the normal finalizer ordering must then pass.
- Three new unit tests cover protected-range overlap, fixed-layout rejection
  and finalizer-fault marker activation after the one-shot claim.

## Verification in this packaging environment

The environment does not contain Cargo, rustc, rustfmt or QEMU. Therefore no
Rust formatting/test, release build, ISO build or QEMU runtime result is
claimed for D54. The source runner expects 98 workspace tests and retains all
D45-D53 acceptance gates.

The exception-containment implementation is not yet guest-fault-injection
verified. A follow-up fixture should deliberately fault inside a finalizer
callback and assert the D54 containment marker, process reaping, and continued
kernel operation.

## Fedora 45 acceptance

Run:

```bash
bash build-linux-l3-d54.sh
```

Expected additional guest marker:

```text
AERA D54 finalizer mappings immutable PASS
```

The inherited markers `AERA D53 finalizer order main->dependency PASS` and
`AERA D53 Ring-3 finalizer dispatch PASS` must still occur exactly once, and
the existing L2-B process must be reaped. The normal mapping-protection fixture
must not emit a D54 finalizer-fault containment marker.

## Integrity

The runner rebuilds a fresh 512-MiB GPT/FAT32 data disk and UEFI ISO by default,
then runs the workspace tests and four-vCPU QEMU workload. Preserve the
executable mode of `build-linux-l3-d54.sh` (0755). No nested `.git` directory,
`target` tree or generated data disk is included in the source ZIP.
