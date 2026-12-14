# AERA D53-R2-R2-R2 — populated lifecycle manifest handoff

## Scope

This source increment advances the D53 lifecycle contract into a loader-built,
read-only Ring-3 handoff:

- Reuses the existing bounded DFS dependency post-order while preserving each
  dependency's stable pre-order mapping slot.
- Re-reads each dependency's bounded lifecycle metadata and constructs runtime
  records with checked load-bias conversion; appends the main ET_EXEC record
  last (load bias zero).
- After dependency and main-image relocations, reads mapped init/fini-array
  entries from the inactive address space and validates every nonzero target
  against the same object's biased executable PT_LOAD ranges. Direct DT_INIT
  and DT_FINI addresses receive the same runtime range check.
- Adds an address-space-owned `read_user_u64` primitive that only reads aligned,
  present, user-accessible mappings backed by frames owned by that address
  space.
- Maps the fixed-size `repr(C)` manifest at `0x00007fff_ffff_d000`, copies the
  descriptor, and changes the page to read-only/NX.
- Publishes the manifest address in the interpreter's initial auxv using the
  private tag `0x6fff0001`.
- Extends the minimal Ring-3 interpreter fixture to validate the manifest magic,
  version, object-count bound, and main-last record before transferring to the
  main executable. It emits `AERA D53 lifecycle manifest handoff PASS`.
- Adds unit tests for biased executable-range checks, manifest ordering/main-last
  placement, and unaligned lifecycle-array address rejection.

## Explicitly not implemented

The kernel never calls application lifecycle functions. The interpreter fixture
validates the manifest but does not yet execute DT_INIT or DT_INIT_ARRAY
constructors, does not track exactly-once initialization, and does not run
DT_FINI_ARRAY/DT_FINI during process exit. No constructor/finalizer ordering
claim is made. The current guest fixtures have empty lifecycle arrays, so
non-empty post-relocation array traversal still needs dedicated guest fixtures.

## Verification

Static checks performed in the packaging environment:

- `bash -n build-linux-l3-d53.sh` passed.
- GNU `as`, `ld`, and `objcopy` rebuilt `doc/linux-l3-d45-interpreter.bin` from
  its updated assembly source; the build runner independently checks this
  source/binary pair.
- Source-contract checks confirmed the bounded post-order loop, main-last
  insertion, mapped-array reads, executable-range checks, read-only manifest
  mapping, auxv publication, interpreter marker requirement, and runner test
  names.
- Archive integrity and executable mode preservation are checked at packaging.

The packaging environment has no `cargo`, `rustc`, `rustfmt`, or
`qemu-system-x86_64`. Therefore this candidate has **not** been formatted,
compiled, workspace-tested, release-built, placed in a fresh ISO, or runtime
verified here. Do not treat the static checks as a substitute for Fedora 45
acceptance.

## Required Fedora 45 acceptance

Run:

```bash
bash build-linux-l3-d53.sh
```

The runner now requires the read-only manifest publication log and the
Ring-3 `AERA D53 lifecycle manifest handoff PASS` marker, in addition to the
D45-D52 guest regressions, process drain, permanent BSP idle IRQ wakeup, and
post-QEMU persistent-disk verification. The expected workspace total is
92 tests if the new tests compile and pass; the runner itself checks each new
D53 test by name.

D53-R2-R2-R1 remains the last user-runtime-verified baseline (89/89 workspace
tests plus inherited QEMU regression gates). R2-R2-R2 is a source candidate
until the complete Fedora runner succeeds.
