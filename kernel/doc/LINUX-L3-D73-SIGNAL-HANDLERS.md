# Linux L3 D73 — signal handler delivery

D73 (2026-12-29, host-tested source milestone; no QEMU run
claimed) is the eighth terminal/shell slice after D66 console
stdin, D67 pipes, D68 fork, D69 wait4/zombie retention, D70
syscall-frame parking, D71 clone/vfork, and D72 signals:
user signal handlers are now real. `rt_sigaction` accepts
handler dispositions, delivery builds a Linux-layout
`rt_sigframe` on the user stack, the handler runs with the
signal blocked (unless `SA_NODEFER`), `rt_sigreturn` (15)
restores a validated context, and a blocking syscall
interrupted by a caught signal returns `EINTR` or retries
under `SA_RESTART`. The D72 handler limit is superseded.

## Installing a handler

- A handler disposition must carry `SA_RESTORER` with a
  non-null user-range restorer address, and the handler
  address itself must be a non-null user-range address.
  Linux x86-64 requires the restorer for `rt_sigaction`
  handler delivery (glibc and musl always supply one);
  without it the handler's return would have nowhere sound
  to land, so install-time `EINVAL` is the honest failure.
  A rejected record stores nothing.
- Supported flags, each with its Linux effect:
  `SA_RESTART`, `SA_NODEFER`, `SA_RESETHAND`, `SA_SIGINFO`,
  `SA_RESTORER`, `SA_NOCLDWAIT`, and `SA_NOCLDSTOP`
  (accepted and stored; no observable effect yet because
  there is no `WUNTRACED` stop reporting for it to
  suppress). `SA_ONSTACK` is `EINVAL`: there is no
  alternate signal stack (`sigaltstack` is not
  implemented), and running the handler on the wrong stack
  silently would be worse than refusing. Any unknown flag
  bit is likewise `EINVAL`, for every disposition, never
  silently ignored. This tightens D72, which stored flags
  verbatim while handlers did not exist.
- `SIGKILL`/`SIGSTOP` still cannot be caught, blocked, or
  ignored. `sa_mask` is stored with `SIGKILL`/`SIGSTOP`
  bits silently cleared. Installing `SIG_IGN` discards a
  pending instance; installing a handler for a pending
  unblocked signal delivers it on the `rt_sigaction` return
  path, as on Linux.
- Whether the handler/restorer pages are mapped executable
  is checked at delivery time (mappings may change after
  install), not at install time.

## Delivery points

A caught signal is delivered at exactly these points, and
no others are claimed:

- **Syscall return** (the running process): self-`kill`,
  unblocking a pending caught signal, installing a handler
  for one, `SIGPIPE`/`SIGINT`/`SIGCHLD` generation to the
  caller, and the next pending signal after `rt_sigreturn`
  are delivered before Ring 3 resumes, on the syscall
  frame. A completed syscall's result and return address
  are saved verbatim (a readerless pipe write still returns
  `EPIPE` after its `SIGPIPE` handler; a console read that
  already has bytes returns them after its `SIGINT`
  handler).
- **Dispatch** (a Ready, parked-woken, or preempted
  process): every path that returns a process to Ring 3
  selects through `mark_running`, so a signal generated
  while the target was not running is delivered there, on
  its saved context, before another user instruction
  executes. This is the preemption/interrupt-return
  delivery point: a compute-bound process that never makes
  a syscall still runs its handler at its next dispatch.
- **Parked-syscall wake**: generation to a process parked
  in blocking `wait4`/pipe/console wakes it at generation
  time (under the manager lock, so the wakeup cannot be
  lost to a racing counterpart event) and marks its saved
  context as the interrupted `syscall` instruction;
  delivery at dispatch then decides `EINTR` versus
  `SA_RESTART` (below). A native sleep/IPC wait wakes
  early (IPC retries its instruction after the handler;
  sleep returns early). A `vfork` parent is deliberately
  not woken: its suspension until child execve/exit is the
  vfork contract, and the handler is delivered at dispatch
  once it resumes. A stopped process is never woken; the
  signal stays pending until `SIGCONT`.

Early-return syscall paths (path-copy errors, `execve`,
`exit`, lifecycle finalizers) do not deliver on that
return; a signal pending across one is delivered at the
next syscall return or dispatch. Selection is
lowest-numbered pending unblocked caught signal first, as
Linux delivers standard signals in number order; the
pending bit is cleared only when delivery commits (frame
written), so a failed frame build never loses the signal
silently at dispatch.

## The frame

The frame is the real Linux x86-64 `rt_sigframe` layout
(560 bytes), built below the 128-byte red zone with SysV
handler-entry alignment (`RSP % 16 == 8`):

- `[RSP]` is the restorer address (`pretcode`); the
  handler is entered with `RDI` = signal number, `RSI` =
  `siginfo` pointer, `RDX` = `ucontext` pointer (passed
  whether or not `SA_SIGINFO` was given, as on Linux),
  `RAX` = 0, and every other register as interrupted.
- `ucontext` at frame + 8: zero `uc_flags`/`uc_link`/
  `uc_stack`, `uc_mcontext` at frame + 48 with the 23
  `gregs` in Linux order (including `REG_RIP`, `REG_RSP`,
  `REG_EFL`, `REG_CSGSFS` reporting the user selectors,
  and `REG_OLDMASK`), a null `fpregs` pointer, and the
  128-byte `uc_sigmask` at frame + 304 whose first word is
  the blocked mask to restore.
- `siginfo` at frame + 432: `si_signo`, `si_errno` 0,
  `si_code == SI_USER`, `si_pid` = the recorded sender
  (the `kill` caller, the exited child for `SIGCHLD`, the
  process itself for `SIGPIPE`/`SIGINT`; the first sender
  is kept when instances coalesce), `si_uid` 0
  (single-user).
- The whole frame is zero-filled before encoding, so no
  stale stack bytes leak into padding or reserved words.
  Frame construction writes through the target address
  space with every spanned page validated writable before
  any byte lands, so delivery to an inactive space (a Ready
  or parked target, from the sender's syscall) is as safe
  as delivery to the running process.

During the handler the blocked mask is the saved mask plus
`sa_mask`, plus the signal itself unless `SA_NODEFER`.
`SA_RESETHAND` resets the disposition to plain `SIG_DFL`
before the handler runs. Nested delivery works: a second
caught signal delivered inside a handler builds its frame
below the handler's stack pointer the same way.

FPU/SIMD state is preserved kernel-side, not in the frame
(`fpregs` is null): each delivery pushes the interrupted
XSAVE image onto a bounded per-process stash (depth 4) and
`rt_sigreturn` pops it back, so the handler sees the
interrupted state and its own SIMD use cannot leak into
the resumed context, and no user-supplied XSAVE image is
ever restored. At depth 4 a further caught signal stays
pending until a handler returns; a blocking syscall it
interrupts in the meantime returns `EINTR` with the
handler still pending for the next delivery point.
`siglongjmp` out of a handler leaks one stash slot the
same way (the depth bound is the documented cost).

If the frame cannot be built — stack pointer outside the
user range, frame pages not writable, handler/restorer not
mapped user-executable — delivery on the syscall-return
path terminates the process with `SIGSEGV` (Linux
force-kills a process whose signal frame cannot be built)
and delivery at dispatch leaves the signal pending for the
next delivery point. A handler is never entered on a torn
or kernel-resident frame.

## rt_sigreturn

`rt_sigreturn` (15) reads the frame at user `RSP - 8` (the
restorer is entered just past the pretcode slot, as on
Linux) and validates it as the security boundary it is —
the frame is user-writable, so nothing in it is trusted:

- `REG_RIP` and `REG_RSP` must be non-null user-range
  addresses naming a mapped user-executable page and a
  writable stack page (at `RSP - 8`) respectively;
- `REG_EFL` is sanitised to arithmetic flags plus IF:
  IOPL, VM, TF, DF, NT, RF, AC, and reserved/high bits a
  forged frame supplies are cleared, so privilege,
  single-stepping, and a cleared interrupt flag cannot be
  restored;
- the blocked mask is sanitised so `SIGKILL`/`SIGSTOP`
  stay unblockable;
- selectors are not read from the frame at all; the user
  code/data selectors are always restored.

Any violation terminates the process with `SIGSEGV`
semantics rather than resuming a forged context. A handler
may legitimately edit its `ucontext` and the edited
registers, RIP/RSP, and mask are honoured within those
bounds. A sigreturn with no matching delivery (forged, or
after `siglongjmp`) still restores the validated frame;
only the FPU pop is skipped when the stash is empty.
After a successful sigreturn, the next pending caught
signal is delivered before the restored context executes.

## EINTR versus SA_RESTART

A blocking `wait4`, pipe read/write, or console read that
transferred nothing and is interrupted by a caught signal
— generated to the parked process, or already deliverable
when the call would park (a caught Ctrl-C `SIGINT` on a
blocking console read is the synchronous case) — never
parks through the handler. After the handler returns:

- without `SA_RESTART`, the call resumes after the
  `syscall` instruction with `RAX == -EINTR` and nothing
  transferred or reaped; the caller decides whether to
  retry;
- with `SA_RESTART`, the saved context retries the
  `syscall` instruction with its original number and
  arguments, re-deciding the whole call (data, space, EOF,
  zombie) exactly as a D70 counterpart wake does, so the
  call cannot double-execute.

A caught `SIGCHLD` therefore interrupts a parent's blocking
`wait4` with `EINTR` (zombie retained for a later wait) or
retries it under `SA_RESTART` (and reaps), as on Linux.
Under `O_NONBLOCK`/`WNOHANG` there is no park to interrupt:
the call returns `EAGAIN`/0 and the handler runs on the
return path with that result saved.

## Inheritance and generated signals

- Fork/clone/vfork inherit handler dispositions (with
  flags, restorer, and `sa_mask`) and the blocked mask;
  pending and recorded senders are empty in the child, and
  the child starts outside any handler (empty FPU stash).
- `execve` resets every caught disposition to `SIG_DFL`
  (flags/restorer/mask cleared), keeps `SIG_IGN`, and
  preserves the blocked mask and pending set, as on Linux.
  A pending signal whose disposition the reset turned into
  a terminating default is acted on at the next delivery
  point that re-scans (unblock, disposition change,
  `SIGCONT`), not before the new image's first instruction
  — a documented deviation carried from D72.
- `SIGCONT` with a handler both resumes a stopped process
  (always, even blocked/ignored) and is then delivered to
  the handler. Stop and default-ignore signals with
  handlers are caught like any other; nothing stops.
- `SIGPIPE` caught: the write returns `EPIPE` and the
  handler runs on the return path. `SIGINT` caught: a
  blocking console read interrupts as above; bytes already
  read are returned first. `SIGCHLD` caught: above.

## Errors

| Condition | Result |
|---|---|
| Handler without `SA_RESTORER`, null/kernel restorer or handler | `EINVAL` (-22), nothing stored |
| `SA_ONSTACK` or unknown flag bit (any disposition) | `EINVAL` (-22), nothing stored |
| Frame cannot be built on syscall return | process terminated by `SIGSEGV` |
| Frame cannot be built at dispatch | signal stays pending |
| `rt_sigreturn` frame unreadable or forged (kernel RIP/RSP, unmapped RIP, unwritable stack) | process terminated by `SIGSEGV` |
| Blocking call interrupted, no `SA_RESTART` | `EINTR` (-4) after the handler |
| Blocking call interrupted, `SA_RESTART` | syscall retried after the handler |

## Limits

- No alternate signal stack (`SA_ONSTACK`/`sigaltstack`),
  no `sigpending`/`sigtimedwait`/`sigqueue`/`tgkill`, no
  real-time signals, no process groups/sessions, no
  `WUNTRACED` reporting, as before. `siginfo` carries only
  `SI_USER` fields; there are no fault `siginfo` codes
  because synchronous fault signals are not generated yet:
  a user page fault outside the D53 finalizer still halts
  the kernel (pre-existing), which is why handler/restorer
  executability is checked at delivery and sigreturn
  targets are mapping-checked.
- Handler nesting is bounded by the depth-4 FPU stash
  (above). Early-return syscall paths deliver at the next
  delivery point, not on that return. A pending
  default-terminate signal across `execve` acts at the
  next re-scan, not before the new image runs.
- The 8-process table, path-based descriptors/cwd, no
  journaling, and the D72 deviations (`SIG_IGN` discards
  even when blocked, Ctrl-C targets the reader, no
  reparenting) are unchanged. AERA is not a completed
  desktop OS or physical-PC certified, and FerriFirm does
  not yet hand off to the kernel (Limine remains the boot
  path).

## Host verification (2026-12-29)

- Kernel workspace: 219/219 host tests passed (ABI 6,
  kernel 158, linux-abi 22, QRE 33; baseline 211/211 at
  D72), including eight new D73 tests: sigaction validation
  (restorer required, `SA_ONSTACK`/unknown flags rejected,
  nothing stored), rt_sigframe layout/encode/decode round
  trip with real Linux offsets, sigreturn validation
  (kernel/null RIP/RSP rejected, privileged RFLAGS and
  `SIGKILL`/`SIGSTOP` mask bits sanitised, edited frames
  honoured), caught generation for every default class
  (terminate/stop/ignore, blocked/stopped queueing,
  `SIGCONT` resume-then-deliver, sender recording and
  coalescing), delivery selection (lowest first,
  `sa_mask`/`SA_NODEFER` handler mask, `SA_RESETHAND`
  reset, peek/commit split), `EINTR` versus `SA_RESTART`
  interrupted-syscall outcomes, and fork/exec handler
  inheritance/reset. Frame construction into a live address
  space, the dispatch/syscall-return redirection, the FPU
  stash pop, and the parked wake are bare-metal-only,
  following the D68–D72 pattern; they are not faked on the
  host and wait for the QEMU checklist below.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D73 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37
  pre-existing warnings, the same count as D72, none in D73
  code). ISO and QEMU guest acceptance were not run for D73
  (no D73 guest fixture exists yet).
  Handler delivery is therefore host-tested only, not yet
  exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk
should verify, in one boot, with serial markers:

- [ ] Install a `SIGUSR1` handler with a restorer,
      `kill(getpid(), SIGUSR1)`: the handler runs with the
      right signum/`siginfo` (`si_pid` = own PID), returns
      through the restorer, and execution resumes after the
      `kill` with registers and blocked mask restored;
      installing without `SA_RESTORER`, with `SA_ONSTACK`,
      and for `SIGKILL` each return `EINVAL` and change
      nothing.
- [ ] A child with a `SIGTERM` handler is killed by its
      parent while compute-bound (no syscalls): the handler
      runs at dispatch and the child exits from the handler
      with a normal status; a second child whose handler
      returns keeps running.
- [ ] Blocking `wait4` interrupted by a caught `SIGUSR1`
      returns `EINTR` without `SA_RESTART` (zombie still
      reapable afterwards) and retries/reaps with
      `SA_RESTART`; the same pair for a blocking pipe read
      and a console read (Ctrl-C `SIGINT` handler).
- [ ] `SIGCHLD` handler: parent parked in `wait4` runs the
      handler on child exit (`si_pid` = child PID), then
      `EINTR` or reap per `SA_RESTART`; `SIGPIPE` handler:
      readerless pipe write returns `EPIPE` after the
      handler; `SIGTSTP` handler: no stop occurs.
- [ ] Masking: the signal is blocked inside its handler
      (a nested `kill` of the same signal is delivered only
      after `rt_sigreturn`), `SA_NODEFER` delivers nested,
      `sa_mask` blocks a second signal during the handler,
      and `SA_RESETHAND` makes the second instance default.
- [ ] Forged sigreturn: a restorer that edits the frame to
      a kernel RIP, a null RSP, IOPL RFLAGS, and a
      `SIGKILL`-blocking mask dies by `SIGSEGV` for the
      first two and resumes sanitised for the last two; a
      handler on an unmapped stack page dies by `SIGSEGV`
      instead of entering the handler.
- [ ] Fork inherits the handler and blocked mask with no
      pending signal in the child; execve resets the
      handler to `SIG_DFL` while `SIG_IGN` and the blocked
      mask survive; FPU state set before delivery is intact
      after the handler clobbers XMM registers.

## Next increment (D74 candidate)

execve argv/envp stack packing (the last piece a shell
needs before job control), then a shell; synchronous fault
signal generation (`SIGSEGV`/`SIGILL` to a handler instead
of halting) and `sigaltstack` are the signal follow-ons.
Superseded: D74 landed 2026-12-30; see
`LINUX-L3-D74-EXECVE-ARGV-ENVP.md`.
