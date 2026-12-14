# D41 — Process-table corruption trace (2026-11-28)

## Evidence from the FIX1 Fedora 45 run

The L3-C guest fixture printed `AERA Linux ABI L3-C: newfstatat/readlink PASS`.
PID 14 then invoked Linux exit and was reaped. The host-side disk verifier
confirmed that the L3-B `WRITE.TXT` payload remained persisted. The run was
not accepted because timer preemption subsequently attempted to select PID 0.

The bounded snapshot from that run reported:

- `current_pid=None`, `next_pid=19`, `occupied=7`.
- PCB slot 0: PID 11, Ready.
- PCB slot 1: PID 0, Ready.
- PCB slot 2: PID 2068, invalid/empty state rendering.
- PCB slot 3 was absent (the slot previously assigned to PID 14).
- PCB slots 4–7 contained PIDs 15–18.

Given the process creation order in the same serial log, slots 1 and 2 had
previously held PIDs 12 and 13, both of which had already emitted exit and reap
messages. This is evidence that the table contents for those reclaimed slots
were corrupted or re-published after their reaping. The log does not establish
the writer or exact corruption point; no root cause is claimed.

## D41 instrumentation

- Added a bounded process-table integrity audit after creation and reaping and
  before termination and scheduler selection.
- Audits reject PID zero, invalid `ProcessState` discriminants and duplicate PIDs.
- Added raw-byte state inspection (`repr(u8)`) for diagnostics. Corrupted enum
  values are no longer formatted with `Debug` in the PID-zero snapshot.
- Added slot/PCB/manager/kernel-stack addresses and create/reap phase markers.
- Scheduler selection helpers inspect raw state bytes and emit a `SELECT-FAULT`
  marker before returning the PID-zero sentinel for invalid entries.
- A rejected scheduler selection now emits a full raw PCB-table snapshot.

This is fault-localisation instrumentation and defensive rejection, not a
repair of the underlying memory corruption. It intentionally does not hide or
skip the invalid slot to make the acceptance run pass.

## Verification status

The supplied serial log is the runtime evidence above. The D41 source package
has only been statically inspected in the authoring environment; Cargo,
rustfmt, workspace tests, release build and QEMU have not been run here because
the Rust toolchain is unavailable. Run `bash build-linux-l3-c.sh` on Fedora 45
and inspect the first `[PCB-TRACE] CORRUPT`, `CREATE`, or `REAP` message. The
first audit phase that fails will narrow the corruption window to the preceding
operation. Overall D40 acceptance remains blocked until the process-table
corruption and scheduler fatal are fixed and the complete acceptance run passes.


## Follow-up D41 run (2026-11-28 06:01)

The subsequent user-supplied serial log localised the first observed invalid
entry more narrowly. PID 12 was reaped from slot 1 and the post-reap audit
passed. PID 13 then completed the L2-B execve replacement test. During PID 13
termination, the pre-termination audit found slot 1 occupied again with
`pid=0` and `raw_state=0`; cleanup stopped before PID 13 was reaped. The L3-C
PID 14 process therefore did not run in this attempt. The host disk verifier
correctly found the original `AERA FAT32 INIT FILE OK` contents because the
L3-B write fixture had not executed in this boot. This is not evidence of a
FAT32 write regression.

Source inspection also found that `KernelStack` was embedded inline in
`ProcessControlBlock`, and the D41 address trace showed the stack base equal to
the PCB object address. This creates an avoidable coupling between writable
stack memory and the `Option<ProcessControlBlock>` slot representation. It is
a concrete structural risk and motivates D42's separation of stack storage;
the log alone does not prove it was the sole writer responsible for the
re-published slot.
