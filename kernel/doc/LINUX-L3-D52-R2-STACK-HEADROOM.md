# D52-R2 — kernel-stack headroom and LAPIC EOI diagnostic

## Initial fault evidence

The earlier D52 run passed 79/79 workspace tests (ABI 6, kernel 34, Linux ABI
6, QRE 33), then faulted after PID 13's dynamic `execve` image replacement and
the D49 GNU-hash marker. It reported a supervisor write page fault at RIP
`0xffffffff8004f64b`, CR2 `0xb0`; disassembly identified the instruction as a
write to `[LAPIC_BASE + 0xb0]`. Earlier APIC snapshots showed
`ACTIVE=true` and `LAPIC_BASE=0xffffa10000000000` after BSP initialization,
SMP startup and SMP self-test.

## Working hypothesis

D52 adds two fixed arrays of 32 version records to retained ELF metadata, plus
version-name storage in each export record. Those values pass through nested
metadata parsing and relocation functions. The original process kernel stack
was 16 KiB. Stack exhaustion/corruption was therefore a credible regression
hypothesis, although the original fault did not prove it.

## R2 changes

- Increase `process::KERNEL_STACK_SIZE` from 16 KiB to 64 KiB. This applies to
the eight process stacks and the dedicated process-exit stack.
- In `apic::eoi`, load `LAPIC_BASE` once with Acquire ordering and use that
exact value for the MMIO write.
- If `ACTIVE` is published but the base is zero, emit `[APIC-FAULT]` with RSP
and CR3 and halt, avoiding the secondary page fault at address `0xB0`.

The EOI guard is diagnostic fail-stop behavior, not a fallback to the PIC.

## Supplied R2 runtime result

The subsequent Fedora 45 four-vCPU QEMU run passed the inherited post-execve
D45–D51 workload, Ring-3 input lifecycle, process-table drain, permanent BSP
idle and hardware-IRQ wakeup gates. It did not contain the D52 versioned guest
fixtures, so it did not verify D52 symbol-version selection. The recovery is
observed, but it does not establish that stack exhaustion was the original
root cause: R2 changed both stack capacity and EOI failure handling.

## R3 acceptance work

R3 adds guest-level exact/default/mismatch fixtures and requires their success
markers in the Fedora runner. Run `bash build-linux-l3-d52.sh` with the normal
four-vCPU configuration. Require all workspace tests, D52 guest markers and
all inherited QEMU acceptance markers. If `[APIC-FAULT]` appears, use its RSP
and CR3 to inspect the active process stack and page-table context. D52 remains
in progress until the complete R3 run passes.
