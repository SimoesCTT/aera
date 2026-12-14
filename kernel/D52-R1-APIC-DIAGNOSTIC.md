# D52-R1 APIC state diagnostic package

This package is the D52-R2 stack-headroom and EOI-diagnostic source candidate, based on the D52-R1 exact-version-resolver source.

## Purpose

The supplied D52 runtime log shows a supervisor write page fault at CR2 `0xB0`, with
optimized code attempting the Local APIC EOI write through a zero `LAPIC_BASE` while
`ACTIVE` was observed true. Source inspection found one explicit `LAPIC_BASE.store`
in `apic::init()` and no store in `init_ap_local()`.

The R1 revision added a read-only `apic::diagnostic_lapic_base()` accessor and emitted
three snapshots:

- immediately after successful BSP APIC initialization;
- immediately after `smp::start()` returns;
- immediately after `smp::self_test()` succeeds.

The expected base is `0xffffa10000000000`.

## R2 source changes and status

The supplied source shows 16-KiB process kernel stacks. D52 adds fixed-size
version metadata and export records to nested ELF parser/relocation frames.
R2 increases each process/exit kernel stack to 64 KiB and changes EOI to load
the LAPIC base once with Acquire ordering. If the published base is zero, the
kernel now reports RSP and CR3 and halts instead of taking a secondary page
fault at `0xB0`.

Stack exhaustion is a plausible explanation for the late zero-base symptom,
but the available logs do not prove it. This is a targeted candidate, not a
claimed root-cause fix. No Rust build, workspace tests, ISO build, or QEMU run
has been performed in this environment; run the Fedora 45 runner and inspect
the new `[APIC-FAULT]` diagnostic if it appears.

Do not mark D52 accepted based on this package. Acceptance still requires the full existing regressions plus guest-side exact-version success, version-mismatch rejection, and rollback evidence.


## R3 continuation

The R2 Fedora run later passed the inherited D45–D51 workload and permanent-idle IRQ checks, but did not execute D52 versioned guests. R3 adds exact/default/mismatch Ring-3 fixtures and extends the FAT32 verifier. Those new guest paths are source-candidate work only until the Fedora 45 runner passes. The R2 stack-size change remains a plausible mitigation, not a proven explanation of the earlier zero LAPIC-base observation.
