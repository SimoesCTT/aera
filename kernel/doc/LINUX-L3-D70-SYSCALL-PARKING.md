# Linux L3 D70 — syscall-frame parking / wait queues

D70 (2026-12-26, host-tested source milestone; no QEMU run
claimed) is the fifth terminal/shell slice after D66 console
stdin, D67 pipes, D68 fork, and D69 wait4/zombie retention: a
blocking Linux syscall that cannot progress now **parks** the
process in the scheduler (`ProcessState::Blocked` with a
`LinuxWaitReason`) and retries the whole syscall when the
counterpart event wakes it, instead of returning `EAGAIN`. This
retires the D67/D69 blocking deviation for pipes and `wait4`,
and replaces the D66 dispatcher `sti; hlt` console wait, so
other processes run while a reader, writer, or parent waits.
`clone`/`vfork` stay `ENOSYS`; there are still no signals.

## Mechanism

- Wait reasons (`kernel/src/process.rs`): `ChildWait
  { requested }` (blocking `wait4`, `-1` any child or a specific
  PID), `PipeRead { pipe_id }`, `PipeWrite { pipe_id }`, and
  `ConsoleRead`. Exactly one wait mechanism may be armed at a
  time across the Linux reason, `sleep_armed`, and
  `ipc_wait_armed`; the PCB table audit rejects any other
  combination and any armed Linux reason on a non-Blocked
  process. Native IPC blocking receive and timed sleep are
  unchanged.
- Parking (`park_linux_syscall`): the saved context resumes two
  bytes before the SYSCALL return address, so the `syscall`
  instruction re-executes with its original number, arguments,
  user stack, and sanitised RFLAGS (the SYSRET epilogue's flag
  clearing, plus IF). Every condition is therefore re-decided
  on retry — user pointers revalidated, pipe counts recounted,
  zombie selection rerun — and a spurious or overtaken wakeup
  (another reader took the data, a sibling zombie was reaped
  first) simply re-parks. The SYSCALL entry stub is abandoned
  exactly as the exit path abandons it: the live FPU image is
  copied from the entry scratch slot into the PCB and the
  scratch depth popped before switching to the next Ready
  process, or to the permanent idle context when none is
  runnable. Validation failures before the commit point degrade
  to `EAGAIN`; failures after detach are fatal halts, never a
  half-parked process. Park/wakeup counters are reported in the
  exit drain summary (`[LINUX-PARK]`).
- Lost-wakeup discipline: the park decision and the arming both
  happen inside one Linux syscall dispatch with IF clear
  (SYSCALL FMASK) on the single BSP, so no counterpart process
  or IRQ can produce the awaited event in between. Wake events
  are issued under the same process-manager lock by the
  counterpart syscall, exit cleanup, or the IRQ0 scan.
- A parked process is never schedulable (selection requires
  Ready, as for sleep/IPC/zombie). When the last runnable
  process exits while blocked waiters remain, the exit path
  enters idle instead of declaring the workload drained; IRQ0
  and counterpart events wake waiters from idle through the
  existing `schedule_from_idle` path. A waiter whose event can
  never come — a single process blocking on a pipe read while
  holding its own write end, or a `wait4` whose child is itself
  blocked on the parent — deadlocks in idle, exactly as it
  would on Linux; the scheduler does not panic.
- Lifecycle: a fork child never inherits an armed wait
  (construction), `execve` clears the reason and wakes pipe
  counterparts of `O_CLOEXEC` ends it closes, and teardown
  clears the reason. Termination wakes pipe counterparts whose
  last end closed; the `ChildWait` wake is issued only after
  zombie retention publishes the zombie state, so a woken
  parent reaps rather than seeing a mid-teardown child.

## Semantics

- **Blocking `wait4`** (no `WNOHANG`, matching live child, no
  zombie): parks in `ChildWait`. A matching child's
  zombification wakes it — any-child waits wake for any child,
  specific-PID waits only for that child, never for a sibling.
  `WNOHANG` still returns 0, no matching child is still
  `ECHILD`, process-group forms and unsupported options are
  still `EINVAL`, and a bad status/rusage pointer is still
  `EFAULT` with the zombie retained (validation is consulted
  only when a zombie would be reaped, including on the retry).
- **Blocking pipe read** (empty pipe, writers open): parks in
  `PipeRead`. A write to that pipe or the closing of its last
  write end (by `close`, dup replacement, execve `O_CLOEXEC`,
  or process teardown) wakes it; the retry returns the bytes
  or EOF (0). Buffered bytes still return at once, and
  `O_NONBLOCK` is still `EAGAIN`.
- **Blocking pipe write** (cannot land: `PIPE_BUF`-atomic write
  larger than the free space, or a completely full pipe): parks
  in `PipeWrite`. A read freeing space or the closing of the
  last read end wakes it; the retry writes or returns `EPIPE`
  (still no `SIGPIPE`). The dispatcher stages at most
  `PIPE_BUF` (4096) bytes per call, so a parked write retries
  whole and never reports a partial count for bytes it has not
  buffered. Zero-length writes still succeed even with no
  readers, and `O_NONBLOCK` is still `EAGAIN`.
- **Blocking console stdin read** (no complete line): parks in
  `ConsoleRead`, replacing the D66 dispatcher wait that kept
  the caller Running on the BSP. Keyboard IRQ1 only queues
  events (its top half takes no locks); the IRQ0 timer scan
  wakes parked console readers once input is queued, and the
  retry drains the queue into the line discipline, re-parking
  if the line is still incomplete. Canonical editing, echo,
  Ctrl-C/D/U/W, EOF, and `O_NONBLOCK` `EAGAIN` are unchanged
  from D66.

## Errors

| Condition | Result |
|---|---|
| Blocking wait4/pipe/console that cannot progress | parks; retries on wake (no `EAGAIN`) |
| Same under `O_NONBLOCK` / `WNOHANG` | `EAGAIN` (-11) / return 0, unchanged |
| Pipe read, no writers | EOF (0), unchanged |
| Pipe write, no readers | `EPIPE` (-32), unchanged |
| wait4, no matching child | `ECHILD` (-10), unchanged |
| Park validation failure (corrupt frame/invariant) | `EAGAIN` (-11) fallback, logged |

## Limits (unchanged boundaries)

- ~~No signals, so no `EINTR`, no `SIGCHLD`, no `SIGPIPE`, and no
  way to interrupt a parked process from outside; wakeups are
  counterpart events only.~~ — superseded by D72
  (`LINUX-L3-D72-SIGNALS.md`): a terminating signal tears a
  parked process down, a stop signal holds it until
  `SIGCONT`, and `SIGCHLD`/`SIGPIPE` are generated; still no
  `EINTR`, because no handler can be installed yet. No `poll`/`select`/`epoll`, no
  threads, no process groups, no reparenting, zero-filled
  `rusage`, as before. ~~No `clone`/`vfork` (still
  `ENOSYS`)~~ — superseded by D71
  (`LINUX-L3-D71-CLONE-VFORK.md`), whose `VforkWait` reason
  extends this parking machinery with a resume-value variant.
- Wakeups are broadcast to every matching waiter (bounded by
  the 8-process table); losers re-park. There is no fairness
  queue, no timeout on any park, and console wake latency is
  bounded by the PIT tick because IRQ1 does not take the
  manager lock.
- The retry re-executes the `syscall` instruction, so the two
  bytes before the return address must be that instruction —
  true for every SYSCALL entry by construction. A parked
  process holds its slot and kernel stack, like a sleeping or
  IPC-blocked one.
- Descriptors and the cwd remain path-based, directory
  timestamps are still not updated, and there is no journaling,
  as before. AERA is not a completed desktop OS or physical-PC
  certified, and FerriFirm does not yet hand off to the kernel
  (Limine remains the boot path).

## Host verification (2026-12-26)

- Kernel workspace: 192/192 host tests passed (ABI 6, kernel
  138, linux-abi 15, QRE 33; baseline 185/185 at D69), including
  seven new D70 tests: `ChildWait` wakes only the matching
  parent/child (sibling and other-parent zombies do not wake a
  specific wait), pipe waiters wake only for their own pipe and
  direction (data/last-writer-close for readers, space/
  last-reader-close for writers), pipe read/write decisions
  (park blocking, `EAGAIN` under `O_NONBLOCK`, EOF/`EPIPE` on
  last-end close), console read park/`EAGAIN` decision,
  blocked-wait validation accepting each reason alone on a
  Blocked process and rejecting armed reasons on other states
  and double-armed waits, and the park retry context
  (`rip - 2`, original arguments, sanitised RFLAGS, user
  selectors/stack). The two D69 blocking-`EAGAIN` assertions now
  assert `Park`. The wake/park decisions are pure functions
  following the D67–D69 pattern; the live park switch, wake
  delivery, and syscall retry are bare-metal-only and wait for
  the QEMU checklist below.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D70 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D69). ISO and QEMU guest
  acceptance were not run for D70 (no D70 guest fixture exists
  yet). Parking behaviour is therefore host-tested only, not
  yet exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] Blocking `wait4(-1, &status, 0, NULL)` with a running
      child does not return `EAGAIN`: the parent parks, the
      child runs and exits 42, the parent wakes and reaps it
      with `WEXITSTATUS(status) == 42`; a second `wait4` returns
      `ECHILD`. Specific-PID wait is not woken by a sibling.
- [ ] Pipe: parent blocks reading an empty pipe, child writes
      and closes; parent wakes with the bytes, then EOF.
      Writer blocks on a full pipe, reader drains; writer wakes
      and completes. Last-reader close wakes a parked writer
      with `EPIPE`; `O_NONBLOCK` ends still return `EAGAIN`.
- [ ] Console: a blocking stdin read parks while another
      process keeps running (scheduler ticks advance); typing a
      line wakes it with the line; Ctrl-D wakes it with EOF;
      `O_NONBLOCK` stdin still returns `EAGAIN` immediately.
- [ ] All-blocked idle: the only processes parked in
      wait4/pipe/console leave the BSP in idle without a panic
      or a false drained-workload report, and a later keyboard
      line or child exit wakes the right waiter.
- [ ] FPU/SIMD state and FS base survive a park/wake cycle;
      fork child and execve image start with no armed wait;
      native IPC blocking receive and timed sleep still park
      and wake as before.
- [ ] `clone` and `vfork` still return `ENOSYS`. (Implemented
      by D71; see its checklist.)
