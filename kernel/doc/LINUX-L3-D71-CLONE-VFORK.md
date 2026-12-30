# Linux L3 D71 — clone (fork-equivalent) and vfork

D71 (2026-12-27, host-tested source milestone; no QEMU run
claimed) is the sixth terminal/shell slice after D66 console
stdin, D67 pipes, D68 fork, D69 wait4/zombie retention, and D70
syscall-frame parking: `clone` (syscall 56) creates a
fork-equivalent child with an optional child stack, FS base,
and tid pointers, and `vfork` (58) creates the same child and
parks the parent until the child execve's or exits. There are
still no threads, no shared address space, and no signals.
**Superseded in part by D72:** signals landed
(`LINUX-L3-D72-SIGNALS.md`); the recorded exit signal is now
honoured at child exit.

## clone semantics

- Argument order is the x86-64 one: `flags`, `stack`,
  `parent_tidptr`, `child_tidptr`, `tls`. The child is the
  exact D68 fork child — deep-copied address space (no
  copy-on-write, no shared VM), descriptor table inherited
  exactly with fresh child-PID capabilities (shared
  `object_id`/`pipe_id`, so file offsets and pipe ends are
  shared), cwd/brk/mmap cursor/live FPU image/lifecycle state
  inherited, `parent_pid` recorded, child resumes at the
  SYSCALL return address with RAX 0, parent returns the child
  PID. `wait4`/zombie retention (D69) and `getppid` work for
  clone children exactly as for fork children. One shared
  creation path (`linux_clone_inner`) serves fork, clone, and
  vfork; the D71 options are the only difference.
- Supported flags (`parse_clone_flags` in the linux-abi crate):
  `CLONE_SETTLS` (0x00080000), `CLONE_PARENT_SETTID`
  (0x00100000), `CLONE_CHILD_CLEARTID` (0x00200000),
  `CLONE_CHILD_SETTID` (0x01000000), and an exit signal
  (`flags & 0xff`) of 0 or `SIGCHLD` (17). The exit signal is
  recorded in the child PCB; no signal is delivered (there are
  no signals yet), so a `SIGCHLD` child is reaped by `wait4`
  as usual and — a documented deviation — a 0-exit-signal
  child is also retained as a zombie for `wait4`, where Linux
  would auto-reap it. That is the safer behaviour until
  signals land: no exit status is silently lost.
  **Superseded by D72:** `SIGCHLD` is now generated to the
  parent at exit and 0 generates nothing; the 0-signal
  zombie retention is kept deliberately (auto-reap only
  under a `SIG_IGN`/`SA_NOCLDWAIT` parent), so no exit
  status is silently lost.
- Child stack: `stack == 0` inherits the parent RSP as fork
  does. A non-zero `stack` becomes the child's RSP verbatim
  (the top of the child's stack, as on Linux), validated with
  the same range rule fork applies to the inherited RSP —
  below the user limit, no alignment requirement, no
  requirement that it name a mapped page — else `EINVAL` with
  no child created.
- `CLONE_SETTLS`: the child's FS base is the `tls` argument
  instead of the inherited base, validated with the
  `ARCH_SET_FS` user-range rule (below the user limit, zero
  allowed), else `EINVAL` with no child created. Without the
  flag the `tls` argument is ignored.
- `CLONE_PARENT_SETTID`: the child PID (i32) is written to
  `parent_tidptr` in the parent. The pointer is validated
  writable before anything is created (`EFAULT`, no child);
  the write happens only after a successful create, so a
  failed clone never touches it.
- `CLONE_CHILD_SETTID`: the child PID (i32) is written to
  `child_tidptr` in the child's own copied address space
  before the child is published, through the HHDM with every
  spanned page validated as a present, user, writable,
  privately owned mapping (an unaligned or page-crossing
  target is handled; a failure writes nothing). The pointer
  is first validated against the parent's space — the deep
  copy replicates leaf flags exactly, so the same range is
  writable in the child — and a bad pointer is `EFAULT` with
  no child created. The parent's copy of the word is not
  touched.
- `CLONE_CHILD_CLEARTID`: `child_tidptr` is stored in the
  child PCB and cleared (i32 = 0) in the child's address
  space at teardown, before that space is destroyed, with the
  same validated HHDM write. The pointer is not validated at
  clone time (as on Linux); at teardown the clear is
  best-effort — a page unmapped or made read-only since clone
  is logged and ignored, never blocking teardown. There is
  no futex wake yet, so a thread waiting on the word is not
  woken; that arrives with futex. A fork/vfork child never
  inherits the parent's stored pointer, and `execve` zeroes
  it so a stale address is never cleared into a fresh image.
- Rejected with `EINVAL`, no partial child, never silently
  ignored: `CLONE_VM`, `CLONE_THREAD`, `CLONE_SIGHAND`,
  `CLONE_FILES`, `CLONE_FS`, `CLONE_SYSVSEM`, `CLONE_PARENT`,
  `CLONE_PTRACE`, `CLONE_UNTRACED`, `CLONE_DETACHED`,
  `CLONE_VFORK` (use the `vfork` syscall), `CLONE_IO`, every
  namespace flag (`CLONE_NEWNS`/`NEWUTS`/`NEWIPC`/`NEWPID`/
  `NEWNET`/`NEWCGROUP`/`NEWUSER`, and `CLONE_NEWTIME`, whose
  0x80 bit lands in the exit-signal byte as the invalid
  signal 128), any exit signal other than 0/`SIGCHLD`, and
  any unknown flag bit. The thread combination libc passes
  (`CLONE_VM|FS|FILES|SIGHAND|THREAD|SYSVSEM|SETTLS|...`) is
  rejected whole, not degraded into a fork. Threads and a
  shared VM are a later gate.
- Other errors are identical to fork: `ESRCH` no current
  process, `EAGAIN` table full/PID exhaustion (decided before
  allocating), `EINVAL` non-user return address or inherited
  stack pointer, `EMFILE` capability exhaustion with rollback,
  `ENOMEM` copy failure. No partial child is ever published.

## vfork semantics

- The child is a deep copy exactly as fork — deliberately
  **not** a shared address space, a documented deviation that
  is stronger than Linux: the parent is parked and cannot
  observe the child, and child writes cannot reach the
  parent's memory at all, where Linux vfork children share
  (and can corrupt) the parent's space until exec/exit.
- The child returns 0 and runs; the parent is parked in the
  scheduler (`LinuxWaitReason::VforkWait { child_pid }`, the
  D70 parking machinery with a resume-value variant) until
  the child either execve's successfully or exits/tears down,
  including a kernel-internal terminate of the child. A
  failed execve issues no wake, so the parent stays parked,
  as on Linux. Wake matching is exact — only the named
  child's exec/teardown/zombie events release the parent; a
  sibling's events and pipe/console activity never do.
- The parked parent does **not** retry the `vfork` syscall
  (that would fork a second child): its saved context resumes
  at the SYSCALL return address with RAX = the child PID, so
  it observes a completed vfork return. The exactly-one-wait
  audit invariant covers the new reason; a fork/clone/vfork
  child never inherits an armed wait; a vfork child that
  itself forks, clones, or vforks works the same way, parking
  on its own child.
- Lost-wakeup discipline is the D70 one: the child is
  published and the parent's wait armed inside one syscall
  dispatch with IF clear, so the child cannot execve or exit
  before the wait exists.
- If parking the parent fails pre-commit validation, the
  child already exists, so the safe degradation is returning
  the child PID unparked (logged) rather than reporting an
  error that would orphan a live child. Post-commit switch
  failure is a fatal halt, as with D70 parking.

## Errors

| Condition | Result |
|---|---|
| Unsupported clone flag / exit signal | `EINVAL` (-22), no child |
| Clone stack or `CLONE_SETTLS` base out of user range | `EINVAL` (-22), no child |
| `CLONE_PARENT_SETTID` pointer not writable | `EFAULT` (-14), no child |
| `CLONE_CHILD_SETTID` pointer not writable | `EFAULT` (-14), no child |
| Table full / PID exhaustion | `EAGAIN` (-11), as fork |
| Capability exhaustion / copy failure | `EMFILE` (-24) / `ENOMEM` (-12), as fork |
| vfork parent park validation failure | child PID returned unparked, logged |

## Limits (unchanged boundaries)

- No threads, no shared VM/files/fs/sighand, no namespaces,
  no `clone3`, no `set_tid_address` syscall yet (the stored
  clear-child-tid pointer is set only by clone), no futex
  wake on clear-child-tid, ~~no signals (no `SIGCHLD` delivery,
  no `EINTR` for a parked vfork parent, no `SIGPIPE`)~~ —
  superseded by D72 (`LINUX-L3-D72-SIGNALS.md`; still no
  handlers/`EINTR`), no reparenting, no process groups,
  zero-filled `rusage`, as before. A 0-exit-signal clone
  child is retained as a zombie instead of auto-reaped
  (above, kept by D72).
- The deep copy is bounded by the 64-frame per-process
  ownership limit and the 8-process table, as with fork; a
  vfork parent holds its slot while parked, like any blocked
  process. Descriptors and the cwd remain path-based,
  directory timestamps are still not updated, and there is
  no journaling, as before. AERA is not a completed desktop
  OS or physical-PC certified, and FerriFirm does not yet
  hand off to the kernel (Limine remains the boot path).

## Host verification (2026-12-27)

- Kernel workspace: 200/200 host tests passed (ABI 6, kernel
  144, linux-abi 17, QRE 33; baseline 192/192 at D70),
  including eight new D71 tests: clone flag parsing (supported
  subset and combinations; every sharing/thread/namespace/
  tracing flag, the libc thread combination, and non-SIGCHLD
  exit signals rejected), vfork wake precision (only the
  named child's exec/teardown/zombie wakes; siblings, other
  parents, pipe/console events, and exec/teardown waking a
  `wait4` parent do not), the vfork resume context (return
  address, not retry; RAX = child PID; sanitised RFLAGS),
  clone stack/FS-base overrides and their `EINVAL` bounds,
  the clone child context on a supplied stack, clone-option
  defaults and the clear-child-tid decision, and the
  blocked-wait audit invariant for `VforkWait`. The deep
  copy, tid-pointer HHDM writes, park switch, and wake
  delivery are bare-metal-only, following the D68–D70 pattern;
  they are not faked on the host and wait for the QEMU
  checklist below.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D71 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37
  pre-existing warnings, the same count as D70, none in D71
  files). ISO and QEMU guest acceptance were not run for D71
  (no D71 guest fixture exists yet). Clone/vfork behaviour is
  therefore host-tested only, not yet exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk
should verify, in one boot, with serial markers:

- [ ] `clone(SIGCHLD, NULL, NULL, NULL, 0)` behaves as fork:
      child returns 0, parent the child PID, memory isolated,
      descriptors/pipe ends shared, `wait4` reaps the child
      with its exit status; `clone(0, ...)` likewise, and the
      child is still retained for `wait4`.
- [ ] `clone` with a supplied stack: the child runs on that
      stack (a marker written below the stack top is visible
      to the child, the parent's stack is untouched); a
      kernel-range stack returns `EINVAL` and creates no child.
- [ ] `CLONE_PARENT_SETTID` writes the child PID into the
      parent's word before clone returns; a bad pointer is
      `EFAULT` with no child. `CLONE_CHILD_SETTID` writes the
      child PID into the child's word only (parent's copy
      unchanged); a read-only target is `EFAULT`, no child.
- [ ] `CLONE_CHILD_CLEARTID`: the child's word is cleared at
      its exit (observed via a shared pipe ordering or a
      second clone reading the copied word), and clearing a
      since-unmapped target does not block teardown.
- [ ] `CLONE_SETTLS` sets the child's FS base
      (`arch_prctl(ARCH_GET_FS)` in the child, parent
      unchanged); a kernel-range `tls` is `EINVAL`.
- [ ] `CLONE_VM`, `CLONE_THREAD`, `CLONE_NEWNS`, the libc
      thread flag combination, and exit signal 9 each return
      `EINVAL` and create no child.
- [ ] `vfork`: the parent does not return until the child
      execve's (parent then returns the child PID, exactly
      once — no second child) or exits (parent returns the
      PID, `wait4` reaps the status); a child whose execve
      fails keeps the parent parked until it exits; the
      child's writes before exec are invisible to the parent.
- [ ] Nested vfork/clone: a vfork child that vforks or clones
      parks on its own child and both parents wake in order;
      a sibling's exit does not wake a vfork parent early.
