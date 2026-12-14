# D51 workload drain — source change record

## Baseline

D50 is the accepted baseline. The user's 2026-11-28 Fedora 45 four-vCPU run
passed GNU-hash-only dependency metadata, D49 dual-hash compatibility, D48
dependency-side RELA, D45 interpreter, 64 workspace tests, process
exit/reaping, and post-QEMU disk/ELF/FAT32 verification.

## Changes in this source candidate

- Added a kernel-owned broker control word and a per-client control word in
  each Ring-3 service's writable data page.
- Made the initial broker a deterministic one-shot lifecycle probe: it exits
  after one bounded input poll even when no keyboard/mouse event is available.
  The previous empty-read path slept and retried forever, so the replacement
  broker was never created in unattended QEMU runs.
- Corrected the replacement broker's machine-code control flow. Its previous
  shutdown branch targeted the sleep/retry block and looped forever instead of
  calling `Exit`. The new branch reaches the normal `Exit` syscall. Empty polls
  now set `EDI=1`, sleep for one timer tick, and re-check the shutdown word.
- Updated both clients to check their supervisor shutdown word before IPC
  receive and to use their normal native Exit syscall when requested.
- Corrected the blocked-client shutdown path: after setting a client's
  shutdown word, the supervisor now sends a targeted `Notify` through the
  broker-owned WRITE endpoint. This wakes a client already parked in
  `RecvIpc`; setting shared memory alone does not wake a blocked receiver.
- Extended the IPC endpoint self-test to verify the targeted notification,
  its broker sender identity, and its client-specific payload.
- Added a supervisor gate that requests client shutdown only when the process
  manager confirms that the registered broker/clients are the only remaining
  process-table entries and each recorded PID still exists. Re-evaluate the
  gate immediately after publishing the replacement broker: the last ordinary
  process can be reaped before the first broker's one-shot poll has exited, so
  the initial reap callback alone is too early to request shutdown.
- After the last client is reaped, request broker shutdown. The broker's normal
  exit/reap path retires its PID and endpoint ownership.
- Added a final gate requiring an empty process table, no current or Ready PID,
  and a fully retired input-service lifecycle before entering permanent BSP
  idle.
- Added four unit tests for the embedded broker/client control-flow fixtures,
  including explicit relative-branch target and Exit-opcode assertions.
- Added D51 process-exit trampoline and scheduler handoff diagnostics: kernel
  exit `RSP`/`RBP`, reaped PID, next PID, saved Ring-3 `RIP`/`RSP`, `CS`,
  `RFLAGS`, and the selected kernel-stack top.
- Added `build-linux-l3-d51.sh`, which waits for final idle plus IRQ wakeup and
  then sends a clean `quit` command through the QEMU monitor. A watchdog is a
  failure bound only, not the success condition.
- Removed three stale `.orig` editor backup files from the source package;
  retained the existing milestone logs, ISO fixture and historical README
  snapshot rather than deleting potentially useful baseline evidence.

## Verification boundary

This package is a source candidate. The current editing environment has no
executable Rust toolchain, QEMU, or xorriso available (`cargo`/`rustc` are not
discoverable on PATH, and direct invocation is denied). No Rust compilation,
workspace test execution, ISO construction, or QEMU run is claimed for this
repair. The previous 67-test/serial run predates these final bytecode fixes; the
new source adds one additional unit test, making 68 expected workspace tests if
all other test counts remain unchanged. The user must run `bash build-linux-l3-d51.sh` on Fedora 45 and provide
the resulting logs for acceptance. D51 is a bounded boot-test lifecycle proof,
not a general service manager or SMP AP queue-drain proof.


## R4 follow-up — aggregate syscall acceptance

The R3 Fedora 45 run passed the D51 lifecycle drain and final BSP idle IRQ
acceptance, and all 68 workspace tests passed. It reported
`[SYSCALL] FAIL` only because the aggregate syscall counter was 1,419 while the
acceptance predicate still required 100,000. D51 now bounds broker/client
lifetimes, so the old minimum reflected the previous unbounded polling
workload. R4 changes the aggregate counter to a nonzero/runaway guard while
retaining exact expected counts for writes, ENOSYS, EFAULT, EBADF and TheLevel
resource operations. The build harness now fails on any `[SYSCALL] FAIL` marker.
This R4 source change still requires a fresh Fedora 45 test/build/QEMU run.
