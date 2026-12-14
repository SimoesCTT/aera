# D51 — orderly Ring-3 workload drain and permanent BSP idle

## Goal

Make the complete boot-time regression workload terminate through ordinary
process lifecycle paths, then prove that the BSP has no runnable process and
has entered its permanent idle context. Do not force-reap or kill a live
service merely to manufacture an idle marker.

## Implementation

- The first Ring-3 broker is a deterministic one-shot lifecycle probe. It exits
  through the normal `Exit` syscall after one bounded input poll, whether the
  poll publishes an event batch or finds no hardware input. Broker replacement
  therefore does not depend on a person pressing a key during unattended QEMU.
- The replacement broker polls a kernel-owned control word at `0x00404000`
  before each input read. An empty poll sleeps for one timer tick before retrying.
  When the control word is set, the shutdown branch reaches the normal `Exit`
  syscall; it does not return to the poll loop.
- Each Ring-3 input client checks a per-process shutdown word at
  `0x00404008` before its IPC receive. A shutdown request exits through the
  normal native `Exit` syscall.
- The supervisor also sends a targeted `Notify` message through the
  broker-owned WRITE endpoint after setting that word. This wakes a client
  already parked inside blocking `RecvIpc`; a shared-memory flag alone cannot
  wake a blocked receiver. A full queue is already non-empty and therefore
  cannot have a registered empty-queue waiter.
- The kernel requests client shutdown only after the process manager confirms
  that the broker and its still-registered clients are the only remaining
  process-table entries. It also verifies that those registered PIDs still
  exist in the process manager before setting the client control words. The
  supervisor re-evaluates this gate immediately after publishing the replacement
  broker: the final non-input process can exit before the first broker has
  completed its one-shot poll, so relying only on the earlier reap callback
  would miss the now-ready shutdown condition.
- Client PIDs are retired only from the normal post-reap callback. After both
  clients are reaped, the kernel sets the broker's control word. The broker
  then exits through its normal Ring-3 `Exit` syscall. No process is force
  terminated or reaped while its context is live.
- The final exit path records a D51 drain snapshot and requires all of the
  following before reporting PASS: process-table count zero, no current PID,
  no Ready PID, broker PID zero, client count zero, exactly one broker
  replacement generation, and broker shutdown requested/observed.
- The permanent idle context is entered only after the final workload has
  drained. The existing idle IRQ path must then report a hardware interrupt
  wakeup. The Fedora build harness waits for both guest markers and uses the
  QEMU monitor `quit` command for a clean host-controlled shutdown.

## Regression tests

Four kernel unit tests inspect the embedded Ring-3 machine-code fixtures:

1. The initial broker exits after one bounded poll even when no hardware input
   is available, making the replacement-generation test deterministic.
2. The replacement broker checks its shutdown flag before polling input.
3. Empty replacement-broker polls sleep for one tick; the shutdown branch
   reaches the normal exit syscall.
4. Both input clients check their supervisor shutdown word before IPC receive
   and retain the normal exit syscall path.

The process-exit trampoline also emits a D51 stack/context handoff trace with
its kernel `RSP`/`RBP`, the reaped PID, selected next PID, saved Ring-3 `RIP`/
`RSP`, `CS`, `RFLAGS`, and selected kernel-stack top. This is intended to make
any future scheduler stall attributable to a concrete process/frame rather
than only the final serial line.

The kernel IPC endpoint self-test additionally verifies that a targeted
shutdown `Notify` is delivered through the broker-owned endpoint with
kernel-stamped sender identity and the intended client PID.

The complete workspace test count should therefore include the D50 baseline
plus these four D51 tests (68 total if the 64-test D50 baseline is unchanged),
subject to the actual Fedora run.

## Bounds and non-goals

D51 validates the bounded boot-time workload and BSP permanent-idle path. It is
not a general service manager, does not add arbitrary process cancellation,
does not prove that every possible kernel worker queue is empty, and does not
prove that SMP AP work queues are drained. The AP scheduler remains separate
from the BSP Ring-3 scheduler. No claim of physical-PC certification is made.

## Fedora 45 acceptance

Run:

```bash
bash build-linux-l3-d51.sh
```

The script regenerates and verifies the persistent GPT/FAT32 test disk,
reproduces the checked-in ELF fixtures, formats and tests the workspace,
builds the release kernel, creates a fresh UEFI ISO, boots four-vCPU QEMU,
requires the D45/D48/D49/D50 and L2/L3 regressions, requires client/broker
shutdown and final process-table drain, requires permanent idle plus an IRQ
wakeup, requests clean QEMU monitor shutdown, and finally verifies the disk.

The user's R3 Fedora 45 run passed the broker/client drain, empty process
 table, permanent BSP idle and final IRQ wakeup, and its workspace test log shows
 68 passed. It also exposed a stale aggregate syscall-count lower bound: 1,419
 calls were observed, while the previous predicate incorrectly required at
 least 100,000. R4 makes that aggregate count a nonzero/runaway guard and makes
 the shell harness reject `[SYSCALL] FAIL` explicitly. D51 remains a source
 candidate until the R4 Fedora 45 run passes the full
workflow and supplies the corresponding logs.
