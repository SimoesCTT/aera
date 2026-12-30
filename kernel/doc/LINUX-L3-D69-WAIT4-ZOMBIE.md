# Linux L3 D69 — wait4 and zombie retention (first slice)

D69 (2026-12-25, host-tested source milestone; no QEMU run
claimed) is the fourth terminal/shell slice after D66 console
stdin, D67 pipes, and D68 fork: a forked child's exit is now
retained as a zombie carrying its exit status, and `wait4`
(syscall 61) reaps it. `exit_group` (231) is implemented as
`exit` (there are no threads yet, so the group is the single
process). `clone`/`vfork` stay `ENOSYS`. Syscall-frame parking —
the other half of the original D69 plan — is explicitly deferred
to D70, so the D67 `EAGAIN` blocking deviation stands (below).
**Superseded by D70 (2026-12-26):** a blocking `wait4` now
parks in the scheduler and retries when a matching child
zombifies; see `LINUX-L3-D70-SYSCALL-PARKING.md`.

## Semantics

- `exit`/`exit_group` record the exit status in the PCB before
  any finalizer redirect or cleanup: the code is masked to its
  low byte and encoded in `WEXITSTATUS` form (`code << 8`), as
  on Linux. A D53 finalizer that exits again overwrites it with
  the final code; a finalizer fault contained by the D54 path
  keeps the originally recorded status (there are no signal
  statuses yet). The native int 0x80 exit records its argument
  the same way, so a forked child leaving through either path is
  waitable. A fresh fork child and a fresh `execve` image start
  with no recorded status.
- At exit teardown the existing order is unchanged — address
  space destroyed, GPU/TheLevel/IPC resources released, every
  descriptor closed, every capability revoked — and only then is
  the retention decision made. A child whose recorded parent is
  still a live process (Ready/Running/Blocked) is retained as a
  **zombie**: a new `ProcessState::Zombie` holding only the PID,
  parent PID, and encoded status. Its kernel stack is zeroed at
  zombification, it holds no descriptors (so pipe EOF/`EPIPE`
  are not delayed until the parent waits), it is never
  schedulable (selection requires Ready, exactly as for
  Terminated), and its slot is not reusable — a table full of
  unreaped zombies is the same fork `EAGAIN` as a table full of
  live processes. The raw-state corruption checks now accept the
  Zombie discriminant.
- A process with no live parent frees its slot immediately, as
  before D69: loader-created processes (parent 0), orphans whose
  parent already exited, and children of a zombie/terminated
  parent (which will never wait). When a process exits, its own
  zombie children are freed with it — there is no reparenting to
  init yet, so retaining them would leak their slots. Its live
  children are untouched: their `getppid` keeps reporting the
  dead parent (the D68 limit), and their own later exit frees
  immediately because the parent is by then gone or a zombie.
- `wait4(pid, status, options, rusage)`:
  - `pid > 0` waits for that specific child; `pid == -1` for any
    child (lowest zombie slot first, deterministically).
    Process-group forms (`pid == 0`, `pid < -1`) are `EINVAL`:
    there are no process groups yet.
  - Only `WNOHANG` (1) is a supported option. `WUNTRACED`,
    `WCONTINUED`, and every other bit are `EINVAL`, never
    silently ignored (no stopped/continued states exist: no
    signals, no job control).
  - On reap, the child PID is returned, the encoded status is
    written as an `i32` to `status` when non-null, a zeroed
    144-byte `struct rusage` is written when `rusage` is non-null
    (layout exact; per-child resource accounting does not exist
    yet, so every field is zero), and the zombie slot is freed.
  - Both pointers are validated before any slot is freed: a bad
    pointer is `EFAULT` and the zombie is retained for a
    corrected call. Validation is consulted only when a zombie
    would actually be reaped, so `ECHILD`/`WNOHANG`-0/`EAGAIN`
    outcomes ignore a bad pointer, as on Linux.
  - No matching child — none at all, a PID that is not the
    caller's child, or one already reaped — is `ECHILD` (-10).
  - A matching live child with no zombie returns 0 under
    `WNOHANG`. Without `WNOHANG` it returned `EAGAIN` (-11) at
    D69, the documented D67 deviation, because a Linux syscall
    frame could not be parked yet. **Superseded by D70:** the
    blocking wait now parks and retries on zombification.
    There is no `SIGCHLD` (no signals at all yet).
    **Superseded by D72:** child exit generates `SIGCHLD`
    honouring the recorded exit signal, and a
    `SIG_IGN`/`SA_NOCLDWAIT` parent auto-reaps; see
    `LINUX-L3-D72-SIGNALS.md`.
- Termination paths excluded from zombie retention, by design:
  the kernel-internal `terminate`/`reap` pair (supervisor and
  lifecycle-test teardown, which has no Linux exit status) frees
  as before, and a general Ring-3 fault still halts the kernel
  for diagnosis rather than terminating the process, so it
  produces no waitable status. The one fault path that does
  terminate — D54 finalizer-fault containment — goes through the
  normal exit trampoline and retains the recorded status above.

## Errors

| Condition | Result |
|---|---|
| No current process | `ESRCH` (-3) |
| Process-group pid (`0`, `< -1`) | `EINVAL` (-22) |
| Unsupported option bits (incl. `WUNTRACED`/`WCONTINUED`) | `EINVAL` (-22) |
| No matching child (none, not a child, already reaped) | `ECHILD` (-10) |
| Live child, no zombie, `WNOHANG` | return 0 |
| Live child, no zombie, blocking | parks since D70 (`EAGAIN` at D69) |
| Bad status/rusage pointer when reaping | `EFAULT` (-14), zombie retained |

## Limits (unchanged boundaries)

- Superseded by D70: syscall-frame parking landed, retiring
  the D67 blocking deviation for pipes and blocking `wait4`;
  console reads park in the scheduler too.
- ~~No `clone`/`vfork` (still `ENOSYS`)~~ — superseded by
  D71 (`LINUX-L3-D71-CLONE-VFORK.md`); clone/vfork children
  are retained and reaped exactly as fork children. Still no
  threads, no `waitid`/`wait3` (x86-64 Linux has no legacy `wait` either),
  no process groups, ~~no `SIGCHLD` or any signals~~ —
  superseded by D72 (`LINUX-L3-D72-SIGNALS.md`: dispositions,
  `kill`, stop/continue, `SIGCHLD`/`SIGPIPE`/`SIGINT`
  generation, signal-death statuses; still no handlers or
  `EINTR`), and no stopped/continued reporting. No reparenting to init: an orphan
  keeps reporting its dead parent from `getppid`, zombie
  grandchildren of an exiting process are freed rather than
  adopted, and `rusage` is zero-filled rather than accounted.
- The 8-process table bounds zombies exactly like live
  processes: a parent that forks without waiting fills the table
  with zombies and further forks return `EAGAIN` until it reaps.
  Descriptors and the cwd remain path-based, directory
  timestamps are still not updated, and there is no journaling,
  as before. AERA is not a completed desktop OS or physical-PC
  certified, and FerriFirm does not yet hand off to the kernel
  (Limine remains the boot path).

## Host verification (2026-12-25)

- Kernel workspace: 185/185 host tests passed (ABI 6, kernel
  131, linux-abi 15, QRE 33; baseline 173/173 at D68), including
  twelve new tests: wait-option parsing (only `WNOHANG`
  accepted), status encoding/masking and `WIFEXITED`/
  `WEXITSTATUS`, the 144-byte `rusage` layout, zombie retention
  only for a live recorded parent (orphan, loader-created, and
  zombie-parent children free immediately), reap with masked
  status freeing the slot and a second wait returning `ECHILD`,
  specific-PID versus any-child selection (a specific live child
  does not reap a sibling zombie), `WNOHANG` 0 versus blocking
  `EAGAIN`, `ECHILD` cases and process-group `EINVAL`, bad
  status/rusage pointers returning `EFAULT` with the zombie
  retained (and not masking `ECHILD`/`WNOHANG`-0), parent exit
  freeing zombie children but not live ones, a zombie holding
  its slot against fork and never being schedulable, and
  teardown closing pipe ends so EOF is not delayed. The wait and
  retention decisions are pure functions over a table snapshot,
  following the D68 pattern; the live teardown/zombification
  path itself is bare-metal-only and waits for the QEMU
  checklist below.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D69 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D68). ISO and QEMU were not run:
  QEMU is not installed in this environment and no large
  toolchain install was done. Wait/zombie behaviour is therefore
  host-tested only, not yet exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `fork`, child `exit(42)`, parent `wait4(-1, &status, 0,
      NULL)` returns the child PID with `WIFEXITED(status)` and
      `WEXITSTATUS(status) == 42` (retrying on `EAGAIN` until the
      child has run); a second `wait4` returns `ECHILD`.
- [ ] Exit-code masking: child `exit(0x1ab)` is reported as
      `WEXITSTATUS == 0xab`; `exit_group(7)` is reported as 7.
- [ ] `WNOHANG` while the child is still running returns 0 and
      reaps nothing; after the child exits it reaps the zombie.
- [ ] Specific-PID wait reaps only that child when two zombies
      exist; waiting on a non-child PID returns `ECHILD`;
      `wait4(0, ...)` and `WUNTRACED` return `EINVAL`.
- [ ] Bad status pointer returns `EFAULT` and the zombie is
      still reaped by a corrected call; non-null `rusage` is
      written zeroed (144 bytes).
- [ ] Pipe EOF at child exit: child holds the only write end,
      parent reads EOF after the child exits but before the
      parent waits.
- [ ] Filling the 8-process table with unreaped zombies makes
      `fork` return `EAGAIN`; reaping one zombie lets a later
      fork succeed. A zombie is never scheduled.
- [ ] Parent exits with an unreaped zombie child: both slots are
      freed (no leak), and a later fork succeeds. Orphan child
      exit frees its slot immediately.
- [ ] `clone` and `vfork` still return `ENOSYS`. (Implemented
      by D71; see its checklist.)
