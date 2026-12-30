# Linux L3 D72 — signals (first slice: dispositions, kill, stop/continue)

D72 (2026-12-28, host-tested source milestone; no QEMU run
claimed) is the seventh terminal/shell slice after D66 console
stdin, D67 pipes, D68 fork, D69 wait4/zombie retention, D70
syscall-frame parking, and D71 clone/vfork: per-process signal
state (pending mask, blocked mask, dispositions, stopped flag),
`rt_sigaction` (13) and `rt_sigprocmask` (14) for `SIG_DFL`/
`SIG_IGN`, `kill` (62), the Linux default-action table for
signals 1–31 including a minimal stopped state with
`SIGCONT` resume, `SIGCHLD` generation honouring the recorded
clone exit signal, `SIGPIPE` generation, console Ctrl-C
`SIGINT`, and signal-death `wait4` statuses. There are still
no user signal handlers, no process groups, and no threads.

> **Superseded in part by D73 (2026-12-29):** handler
> delivery is now real — `rt_sigaction` accepts handler
> dispositions with `SA_RESTORER`, `rt_sigframe` delivery
> runs on the syscall-return and dispatch paths,
> `rt_sigreturn` restores a validated context, and
> `EINTR`/`SA_RESTART` apply to interrupted blocking
> calls. The handler decision, `rt_sigreturn` `ENOSYS`,
> no-`EINTR`, and flag-effect limits below describe D72
> as shipped and no longer hold; see
> `LINUX-L3-D73-SIGNAL-HANDLERS.md`. Everything else in
> this document (state, inheritance, `kill`, default
> actions, stop/continue, generated signals) stands.

## The handler decision (read this first)

**User handlers are not accepted.** `rt_sigaction` with a
handler other than `SIG_DFL` (0) or `SIG_IGN` (1) returns
`EINVAL` and stores nothing. A handler that is accepted but
never called would silently break every program that installs
one — worse than refusing — so D72 refuses honestly.

Real handler delivery was assessed against the actual return
paths and deferred as its own increment, because it is not
one mechanism but four, none of them guest-verifiable today
(QEMU is absent in this environment):

- the SYSCALL return path (mutable frame, `rcx`/`r11`/saved
  user RSP) would need an `rt_sigframe` built on the user
  stack with the exact x86-64 `ucontext`/`sigcontext` layout
  libc's restorer and `rt_sigreturn` (15) expect;
- the timer-preemption and IRQ return paths (`ExceptionFrame`
  in the scheduler) would need the same frame built for a
  process interrupted outside any syscall, or delivery would
  wait for its next syscall;
- the D70 parked-syscall wake path would need to choose
  between retry, `EINTR`, and handler entry on the saved
  retry context without double-executing the syscall;
- FPU/SIMD state would need saving into the frame and
  restoring in `rt_sigreturn`, alongside validating the
  user-supplied return context (RIP/RSP/RFLAGS/selectors/
  blocked mask) so a forged frame cannot escalate privilege.

`rt_sigreturn` therefore stays `ENOSYS`, `SA_RESTART`/
`SA_NODEFER`/`SA_RESETHAND`/`SA_ONSTACK`/`SA_SIGINFO` have no
effect (they are stored and reported through `oldact`
verbatim), and there is no `EINTR`: Linux interrupts a
blocking syscall only for a caught signal, and this slice
has none. Handler delivery plus `EINTR` is the D73 candidate
below.

## Signal state and inheritance

- Each process carries a pending mask, a blocked mask, one
  disposition record per standard signal (handler, flags,
  restorer, mask — stored/reported verbatim, only
  `SA_NOCLDWAIT` on `SIGCHLD` changes behaviour), and a
  stopped flag. Only signals 1–31 exist; real-time signals
  (32–64) are `EINVAL` in `kill`/`rt_sigaction` rather than
  queued without `siginfo`. Standard signals coalesce: one
  pending bit per signal.
- A pending bit is set only while the signal cannot currently
  be acted on (blocked, or the process stopped for a
  terminating signal). Generation acts at once otherwise;
  unblocking, `SIGCONT`, and disposition changes re-scan the
  pending mask, so no deliverable signal sits queued.
- Fork/clone/vfork, per Linux: blocked mask and dispositions
  are inherited, the pending set is **empty** in the child
  (pending signals are not inherited — a `SIGINT` pending on
  the parent must not kill the child), and the child is not
  stopped.
- `execve`, per Linux: blocked mask and pending set are
  preserved, `SIG_IGN` dispositions (with their flags) stay
  ignored, and every other disposition resets to `SIG_DFL`
  with flags/restorer/mask cleared — the rule that also
  resets caught handlers, of which this slice has none.
  (`SIGCHLD` `SIG_DFL`+`SA_NOCLDWAIT` therefore loses
  `SA_NOCLDWAIT` across execve, as on Linux.)
- Teardown clears all signal state, so a retained zombie
  holds none and a reused slot starts clean.

## rt_sigaction and rt_sigprocmask

- `sigsetsize` must be 8 (the kernel's one-word mask) or
  `EINVAL`. Both user pointers are validated before anything
  changes, so `EFAULT` installs nothing and writes no partial
  `oldact`/`oldset`. The kernel `struct sigaction` copied is
  the 32-byte x86-64 layout (handler, flags, restorer, mask);
  libc translates its larger user struct.
- `rt_sigaction`: signal outside 1–31 is `EINVAL`;
  `SIGKILL`/`SIGSTOP` are `EINVAL` for any new disposition
  (they cannot be caught, blocked, or ignored), while a pure
  query (`act == NULL`) still works; a handler other than
  `SIG_DFL`/`SIG_IGN` is `EINVAL`, never stored (above).
  Installing `SIG_IGN` discards a pending instance, as on
  Linux. `sa_mask` is stored with `SIGKILL`/`SIGSTOP` bits
  silently cleared.
- `rt_sigprocmask`: `SIG_BLOCK`/`SIG_UNBLOCK`/`SIG_SETMASK`;
  `how` is validated only when a set is given (a NULL set is
  a pure query), as on Linux. `SIGKILL`/`SIGSTOP` bits in the
  set are silently cleared; real-time-signal bits are stored
  and reported verbatim even though nothing generates them.
  Unblocking a pending terminating signal kills the caller
  before the syscall returns, and unblocking a pending stop
  signal stops it (resuming with return 0 after `SIGCONT`),
  as Linux delivers on the return path.

## kill

- `pid > 0` only. `pid == 0` and `pid < -1` name process
  groups and `pid == -1` broadcasts; AERA has no process
  groups, so all three are `EINVAL` rather than signalling a
  wrong set of processes (a documented deviation).
- Signal 0 is the existence check. Signals outside 0–31 are
  `EINVAL`, decided before the target. An unknown PID (or one
  mid-teardown) is `ESRCH`. A zombie exists: `kill` succeeds
  and the signal is discarded, as on Linux.
- No permission model beyond single-user: every process may
  signal every other, including itself and PID 1 (there is
  no init protection), so `EPERM` never occurs.
- A terminating signal to another process tears it down
  immediately (address space, descriptors, capabilities —
  waking pipe counterparts and any `vfork` parent) and
  retains it as a zombie for its parent's `wait4`, generating
  its recorded exit signal to the parent. The target may be
  Ready, parked in any D70 wait, sleeping, IPC-blocked, or
  stopped; teardown clears every wait mechanism and the
  stopped flag, so no wakeup can resurrect it. A teardown
  failure is `EAGAIN`. Self-termination records the signal
  status and enters exit cleanup without running the D53
  lifecycle finalizers, as Linux runs no `atexit` handlers on
  a signal death.

## Default actions, stop/continue

- The Linux table for 1–31: terminate (`SIGHUP`, `SIGINT`,
  `SIGKILL`, `SIGUSR1/2`, `SIGPIPE`, `SIGALRM`, `SIGTERM`,
  `SIGSTKFLT`, `SIGVTALRM`, `SIGPROF`, `SIGIO`, `SIGPWR`),
  core (`SIGQUIT`, `SIGILL`, `SIGTRAP`, `SIGABRT`, `SIGBUS`,
  `SIGFPE`, `SIGSEGV`, `SIGSYS`, `SIGXCPU`, `SIGXFSZ`),
  ignore (`SIGCHLD`, `SIGURG`, `SIGWINCH`), continue
  (`SIGCONT`), stop (`SIGSTOP`, `SIGTSTP`, `SIGTTIN`,
  `SIGTTOU`). Core signals terminate like the rest; AERA
  writes no core dump, so their wait status is the signal
  number with **no** `WCOREDUMP` bit — the bit means a core
  was dumped, and claiming it would be false.
  `WIFSIGNALED`/`WTERMSIG` encode as on Linux.
- `SIGKILL` always terminates, blocked or stopped.
  `SIGSTOP` always stops. An explicit `SIG_IGN` discards at
  once, even when blocked (a later `sigpending`, not yet
  implemented, would not report it — a documented deviation).
  A default-ignore signal queues while blocked and is
  discarded on unblock, as on Linux.
- Minimal stopped state, not job control: a stopped Ready
  process is never selected (selection and `mark_running`
  both refuse it); a stopped Blocked process keeps its wait
  reason, is woken to Ready by its counterpart event, and
  retries its syscall only after `SIGCONT`, so no syscall
  executes twice or is lost; a process that stops itself
  parks in `LinuxWaitReason::SignalStop` resuming after the
  syscall with RAX 0, never retrying it (retrying `kill`
  would re-stop it). `SIGCONT` always resumes a stopped
  process — even when blocked or ignored, as on Linux —
  cancels pending stop signals, and then acts on any
  terminating signal queued while stopped. There is no
  `WUNTRACED`/`WCONTINUED` reporting (still `EINVAL` in
  `wait4`), no process-group stop, and Ctrl-Z generates
  nothing yet, so a shell cannot do job control with this
  slice; it can stop, continue, and kill individual PIDs.

## Generated signals

- **SIGCHLD**: at child exit (normal exit or signal death)
  the recorded clone exit signal is honoured: `SIGCHLD` is
  generated to a live parent (discarded under
  `SIG_DFL`/`SIG_IGN`, queued while blocked), and 0
  generates nothing. Zombie retention for `wait4` applies
  either way — a 0-exit-signal child is still retained, the
  D71 deviation kept deliberately so no exit status is
  silently lost — **unless** the parent's `SIGCHLD`
  disposition is `SIG_IGN` or `SA_NOCLDWAIT`, in which case
  the child is auto-reaped as on Linux, a parent parked in
  `wait4` wakes to `ECHILD`, and a `vfork` parent still wakes
  on teardown. Setting `SIG_IGN` does not reap zombies that
  already exist; they remain for `wait4` (a documented
  deviation). Generation alone never wakes a parent parked
  outside `wait4`/`vfork`: no handler, no `EINTR`.
- **SIGPIPE**: a pipe write with no read ends generates
  `SIGPIPE` to the writer. Default disposition terminates
  the writer with the `SIGPIPE` wait status instead of
  returning `EPIPE`; `SIG_IGN` returns `EPIPE` only; blocked
  queues it pending and returns `EPIPE`. No bytes were
  buffered, so a parked writer woken by the last reader
  closing dies (or sees `EPIPE`) exactly once. Zero-length
  writes still succeed with no readers and generate nothing.
- **SIGINT**: console Ctrl-C generates `SIGINT` to the
  **reading** process when it drains the keyboard queue.
  There is no foreground process group, so the reader is the
  only sound target: a process that never reads stdin is
  never interrupted by Ctrl-C, and Ctrl-C typed while nobody
  reads is delivered to the next reader (documented
  deviations). The D66 line discipline still discards the
  edited line and echoes `^C` (completed lines stay
  readable); default disposition then terminates the reader
  instead of returning input, `SIG_IGN` discards the signal
  and the read proceeds, blocked queues it pending and the
  read proceeds. Repeated Ctrl-C in one drain coalesces.
  Ctrl-backslash (`SIGQUIT`) and Ctrl-Z (`SIGTSTP`) generate
  nothing yet.

## Wake/EINTR semantics

A parked process (blocking `wait4`/pipe/console, `vfork`
parent, sleep, IPC) that receives a signal is never left
sleeping through an action: a terminating signal tears it
down where it sits, a stop signal holds it out of selection
until `SIGCONT` (its syscall then retries exactly once), and
`SIGCONT` releases a self-stop park. Blocked, ignored, and
default-ignore signals do not wake it at all. There is no
`EINTR` in this slice, honestly: Linux returns `EINTR` only
when a caught handler runs, and no handler can be installed
yet. When handlers land (D73 candidate), `EINTR` versus
`SA_RESTART` retry is decided on the same parked contexts.

## Errors

| Condition | Result |
|---|---|
| `sigsetsize != 8` | `EINVAL` (-22) |
| Bad `act`/`oldact`/`set`/`oldset` pointer | `EFAULT` (-14), nothing changed |
| Signal outside 1–31 (`rt_sigaction`) / 0–31 (`kill`) | `EINVAL` (-22) |
| `SIGKILL`/`SIGSTOP` disposition change | `EINVAL` (-22) |
| Handler other than `SIG_DFL`/`SIG_IGN` | `EINVAL` (-22), never stored |
| Invalid `rt_sigprocmask` `how` (with a set) | `EINVAL` (-22) |
| `kill` group/broadcast pid (`0`, `-1`, `< -1`) | `EINVAL` (-22), no process groups |
| `kill` unknown PID | `ESRCH` (-3) |
| `kill` zombie / signal 0 on existing PID | success, signal discarded |
| Signal teardown failure | `EAGAIN` (-11) |
| `rt_sigreturn` (15) | `ENOSYS` (-38), no handlers yet |

## Limits (unchanged boundaries)

- No user handlers/`rt_sigreturn`/`EINTR` (above), no
  `sigpending`/`sigtimedwait`/`sigqueue`/`tgkill`, no
  real-time signals, no `siginfo`, no alternate signal
  stack, no process groups/sessions/controlling terminal,
  no `WUNTRACED` job-control reporting, no reparenting,
  zero-filled `rusage`, as before. `SIG_IGN` discards even
  when blocked; setting `SIGCHLD` to `SIG_IGN` does not reap
  pre-existing zombies; Ctrl-C targets the reader, not a
  foreground group; a stopped process with no runnable peer
  to `SIGCONT` it leaves the workload looking drained to the
  exit path rather than idling forever.
- The 8-process table bounds stopped/zombie processes like
  live ones. Descriptors and the cwd remain path-based,
  directory timestamps are still not updated, and there is
  no journaling, as before. AERA is not a completed desktop
  OS or physical-PC certified, and FerriFirm does not yet
  hand off to the kernel (Limine remains the boot path).

## Host verification (2026-12-28)

- Kernel workspace: 211/211 host tests passed (ABI 6, kernel
  153, linux-abi 19, QRE 33; baseline 200/200 at D71),
  including eleven new D72 tests: signal numbers/default
  table/mask contract and signal wait-status encoding
  (linux-abi); `rt_sigaction` validation (handler rejection
  with nothing stored, `SIGKILL`/`SIGSTOP`, `SIG_IGN`
  discarding pending, `SA_NOCLDWAIT` auto-reap selection),
  `rt_sigprocmask` operations and unblock delivery
  (terminate/stop/discard), generation decisions (default
  actions, blocked/ignored queueing, `SIGKILL`/`SIGSTOP`
  unblockable, `SIGCONT` resume cancelling pending stops),
  `kill` targeting/errors (group forms, `ESRCH`, zombie,
  signal-first validation), fork/exec inheritance,
  `SIGCHLD`/`SIGPIPE`/`SIGINT` generation decisions,
  `SignalStop` wake precision, pending-delivery ordering,
  and `wait4` reaping a signal-death status. The live
  teardown of another process, the self-terminate trampoline,
  the `SignalStop` park switch, and selection skipping are
  bare-metal-only, following the D68–D71 pattern; they are
  not faked on the host and wait for the QEMU checklist
  below.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D72 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37
  pre-existing warnings, the same count as D71, none in D72
  files). ISO and QEMU guest acceptance were not run for D72
  (QEMU is absent and no D72 guest fixture exists yet).
  Signal behaviour is therefore host-tested only, not yet
  exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk
should verify, in one boot, with serial markers:

- [ ] `rt_sigaction(SIGTERM, SIG_IGN)` then `kill(getpid(),
      SIGTERM)` returns 0 and the process lives;
      `rt_sigaction` with a handler address, for `SIGKILL`,
      and with `sigsetsize != 8` each return `EINVAL` and
      change nothing; `oldact` reports the previous
      disposition.
- [ ] `kill(child, SIGTERM)`: the child dies, `wait4`
      reports `WIFSIGNALED`/`WTERMSIG == SIGTERM` with no
      `WCOREDUMP`; `kill(unknown, 0)` is `ESRCH`,
      `kill(0, SIGTERM)` and `kill(-1, SIGTERM)` are
      `EINVAL`, `kill(zombie, SIGKILL)` succeeds.
- [ ] Blocked delivery: block `SIGTERM`, `kill(getpid(),
      SIGTERM)` returns 0, unblocking terminates the process
      with the `SIGTERM` status before `rt_sigprocmask`
      returns; `SIGKILL` kills a blocked, stopped child.
- [ ] Stop/continue: `kill(child, SIGSTOP)` halts its
      progress markers, `kill(child, SIGCONT)` resumes them;
      a child stopped while parked on a pipe read retries
      and completes the read after `SIGCONT`; `kill(getpid(),
      SIGTSTP)` returns 0 only after another process sends
      `SIGCONT`; a `SIGTERM` queued while stopped kills on
      `SIGCONT`.
- [ ] `SIGCHLD`: a parent blocking `SIGCHLD` finds it
      pending after child exit (observed via unblock
      discard/`wait4` still reaping); a `SIG_IGN` parent's
      child is auto-reaped (`wait4` is `ECHILD`); a
      0-exit-signal clone child generates no `SIGCHLD` and
      is still reaped by `wait4`.
- [ ] `SIGPIPE`: writing a pipe with no readers kills the
      writer by default (`WTERMSIG == SIGPIPE`), returns
      `EPIPE` under `SIG_IGN`, and returns `EPIPE` with the
      signal pending under block (unblocking then kills).
- [ ] Ctrl-C while a child blocks reading stdin kills the
      reader by default (`WTERMSIG == SIGINT`), and the read
      proceeds under `SIG_IGN`/blocked; fork inherits the
      blocked mask/dispositions with an empty pending set,
      and execve preserves blocked/pending/`SIG_IGN` while
      resetting other dispositions.

## Next increment (D73 candidate)

Handler delivery: `rt_sigframe` construction on the syscall
and preemption return paths, `rt_sigreturn` with validated
context restore (registers, RFLAGS, blocked mask, FPU
image), `SA_RESTART` versus `EINTR` for parked syscalls,
and accepting handler dispositions only once delivery is
real. A shell also still needs argv/envp stack packing in
`execve`; whichever lands first, the other follows.
