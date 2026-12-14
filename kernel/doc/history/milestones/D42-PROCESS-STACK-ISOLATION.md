# D42 — Separate process kernel stacks from PCB slots (2026-11-28)

## Motivation

The D41 run's first invalid entry appeared in slot 1 after PID 12 had been
reaped. The D41 source also stored each writable 16 KiB `KernelStack` inline
inside its `ProcessControlBlock`. The serial trace showed the stack base equal
to the PCB object address. This couples writable stack memory to the storage
and compiler-selected representation of `Option<ProcessControlBlock>`.

The available evidence makes this a concrete structural hazard, but does not
prove it is the only cause of the D41 corruption. D42 removes this aliasing
possibility and adds runtime checks that the syscall frame belongs to the
currently running process's stack.

## Changes

- Moved the eight stationary 16 KiB process kernel stacks into a separate
  fixed static pool indexed by process-table slot.
- Replaced the inline PCB stack field with a small `kernel_stack_slot` index.
- Kept stack ownership stable for the lifetime of each process and preserved
  stack lookup for interrupt-frame/FPU ownership.
- Clear a stack when a slot is allocated and after its owner is reaped.
- Reject reaping if the target stack is still the active CPU kernel stack.
- Extend process-table audits to reject invalid stack bounds, PCB/stack overlap,
  and overlap between any two live process stacks.
- Emit PCB and independent stack address ranges on process creation.
- Validate every Linux SYSCALL frame against the current process's expected
  stack range; emit `[SYSCALL-STACK] FATAL` and return `-EIO` on mismatch.
- Make `build-linux-l3-c.sh` report process-table, stack, syscall-stack,
  process-lifecycle and scheduler fatals before checking the disk image. The
  post-QEMU disk verifier now runs only after all guest functional markers and
  the L3-C process exit/reap markers have passed, avoiding a misleading
  unchanged-fixture report when the guest aborted before the storage test.

## Acceptance and limitations

At source delivery, D42 had not yet been built or run in the authoring
environment, which lacked the Rust toolchain. The subsequent Fedora 45 run is
recorded in the validation update below: the release build and ISO rebuild
succeeded, all L2/L3 fixtures passed, PID 14 exited and was reaped, the host
persistence verifier passed, and the prior process-table/scheduler fatal did
not recur. L3-C is accepted for this QEMU scope. The acceptance run is not a
claim of exhaustive proof against every concurrency or process-lifetime bug.

This change preserves the BSP-only process scheduler. It does not claim
multi-CPU process scheduling or resolve unrelated device/IRQ acceptance gates.


## Fedora 45 validation update (2026-11-28)

The user's D42 run completed the release build and ISO reconstruction, passed
the L2-A/L2-B/L3-A/L3-B/L3-C guest regression markers, reaped the L3-C PID 14
process, and passed post-QEMU `WRITE.TXT` persistence verification. The uploaded
serial trace shows separate per-process kernel-stack ranges and no recurrence
of the D41 PID-zero corruption or the prior scheduler fatal. D42 is validated
for this acceptance path; this is not a claim that every possible process
lifetime or concurrency race has been exhaustively proven absent.
