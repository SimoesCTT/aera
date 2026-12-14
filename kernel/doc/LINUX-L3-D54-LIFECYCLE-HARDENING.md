# D54 — Ring-3 lifecycle finalizer hardening

## Status

D54 is a source candidate based on the runtime-accepted D53-R2-R2-R4 baseline.
The source package adds mapping protections and a process-exit containment path
for synchronous user exceptions during finalizer execution. Fedora 45 Rust
formatting/tests, kernel build, fresh ISO, QEMU and post-run disk verification
are still required before acceptance.

## Protected lifecycle mappings

A dynamically linked process owns three protected user mapping ranges for the
lifetime of its image:

- The read-only lifecycle manifest page.
- The interpreter page containing the fixed D53 finalizer entry.
- The interpreter's dedicated 16-KiB finalizer stack.

The process-owned lifecycle record derives these ranges only after validating
the fixed interpreter ABI (`0x40000000` base, finalizer entry at `+0x1400`,
stack at `+0x4000..+0x8000`) and a page-aligned user manifest. Unknown layouts
are rejected rather than protecting guessed ranges. Linux `munmap` and
`mprotect` reject any request whose rounded page range overlaps one of these
protected mappings, returning `-EINVAL` before modifying page tables. The
ordinary anonymous mmap allocator remains in its separate lower range.

The guest fixture exercises attempts to remove the interpreter stack and
manifest pages and to change permissions on the finalizer code, manifest and
stack. It expects all five requests to return `-EINVAL`, then continues normal reverse
finalization and process reaping.

## Finalizer exception containment

The per-process exactly-once claim is also the active-finalization marker. If a
synchronous user exception occurs while that marker is set, the exception
handler logs the vector, saved RIP and error code, then switches to the
independent process-exit stack and enters the existing cleanup trampoline.
The finalizer guard remains claimed, so a fault cannot re-enter callbacks.
Double fault, NMI and machine-check exceptions remain fatal and are not
converted into ordinary process exit.

The normal D54 guest path verifies mapping protections and verifies that no
unexpected finalizer fault occurred. The fault-containment branch is
implemented but still needs a dedicated guest fault-injection fixture before
its runtime behavior can be called verified. Unit coverage verifies that the
containment marker becomes active only after the one-shot exit claim.

## Tests and acceptance gates

New unit tests cover:

- Manifest, finalizer code and finalizer stack overlap detection, including
  partial-page intersections and adjacent non-overlapping ranges.
- Rejection of unknown interpreter layouts.
- Activation of the finalizer-fault containment state only after the one-shot
  claim.

The D54 runner retains all D45-D53 acceptance gates and adds the guest marker
`AERA D54 finalizer mappings immutable PASS`. It also requires the original
D53 reverse-order finalizer marker, interpreter completion marker and process
reaping, and rejects unexpected finalizer-fault containment in the normal
mapping-protection fixture.

Run on Fedora 45:

```bash
bash build-linux-l3-d54.sh
```

The runner creates a fresh D54 ISO and persistent GPT/FAT32 disk by default,
executes the complete workspace test suite, boots four-vCPU QEMU, and performs
the inherited serial/debugcon and disk-verification gates. ACPI topology and
AP admission must be distinguished: report actual online CPU counts from the
runtime log rather than inferring them from MADT discovery alone.

## Explicit limitations

- The finalizer layout is a fixed interpreter ABI, not a general dynamic
  linker ABI with arbitrary interpreter bases.
- The normal guest fixture proves `munmap`/`mprotect` rejection for the
  protected mappings. A separate deliberate callback-fault guest fixture is
  still outstanding.
- `exit_group`, thread groups, cancellation, callback fault recovery policies
  beyond terminating the affected process, interpreter re-entry and dynamic
  loading reference counts remain future work.
