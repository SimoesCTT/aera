# Linux L3 D68 — fork (first slice)

D68 (2026-12-24, host-tested source milestone; no QEMU run
claimed) is the third terminal/shell slice after D66 console
stdin and D67 pipes: `fork` (syscall 57) duplicates the current
Linux process so a shell can hand pipe ends and descriptors to a
child, and `getppid` (110) reports the recorded parent.
`getpid` (39) already existed. `clone`/`vfork` stay `ENOSYS`;
`wait4` and zombie retention are the next slice (D69).

## Semantics

- The child's address space is a **deep copy, no copy-on-write**:
  a fresh kernel-rooted space is created, the parent's user half
  (PML4 0..256, then PDPT, PD, PT; no huge pages exist and the
  pre-copy validation rejects them) is walked, every reachable
  intermediate table and data page gets a new frame with its
  contents copied through the HHDM, and leaf flags are replicated
  exactly — writable, NX, and a clear leaf U/S bit for
  `PROT_NONE` pages included. Writes in either process after the
  fork are therefore invisible to the other. Unmapped frames the
  parent retains in its ownership list are not copied. The parent
  tree is fully validated before anything is allocated, so the
  child frame need is bounded by the parent's reachable frame
  count (at most the 64-frame ownership limit); on any failure
  mid-copy the partial child is destroyed and the parent is
  untouched. The copy runs under the address-space lock with the
  parent's CR3 active and interrupts disabled: every frame is
  reached through the HHDM in the shared kernel half, which is
  identical in the parent, child, and permanent kernel roots, so
  no CR3 switch is needed for the copy, and the never-active
  child needs no TLB invalidation.
- The child is a new process: fresh PID, `Ready` state, its own
  kernel-stack slot in the 8-process table, and `parent_pid`
  recorded. It inherits the descriptor table exactly — same
  slots, `object_id`/`pipe_id`, path, offset, access mode, and
  append/cloexec/nonblock/largefile flags — so file offsets and
  pipe ends are shared with the parent as on Linux: pipe
  open-end counts span both tables by construction (EOF/EPIPE
  wait for the last end in either process), and shared-offset
  and `F_SETFL` status updates now apply across every process
  table, not just duplicates within one table. Authority is
  never copied: each non-stdio descriptor gets a fresh capability
  bound to the child PID (stdio stays capability 0, as in `dup`),
  plus the graphics-service grant every created process
  receives; if any grant fails, every already-granted child
  capability is rolled back and no child is published. The cwd,
  program break, mmap cursor, FS base, and lifecycle-exit state
  (including its already-started guard) are inherited; scheduler
  counters start at zero and sleep/IPC wait state is cleared.
  The FPU image is the live user extended state the syscall
  entry stub saved into the per-CPU scratch image, not the
  parent's stale PCB image from its last context switch.
- The child resumes at the parent's SYSCALL return address with
  the parent's user stack pointer and general-purpose registers,
  RAX 0 (the child fork return), RCX/R11 carrying the return
  address and RFLAGS exactly as the SYSCALL instruction clobbers
  them, and RFLAGS sanitised exactly as the SYSRET exit path does
  (TF/DF/IOPL/NT/RF/VM/AC cleared, reserved bit and IF set). The
  parent returns the child PID. The child is schedulable by the
  existing scheduler with no special case: timer preemption and
  yield pick it up as `Ready`, dispatch restores its FS base from
  its PCB, activation installs its CR3, and the interrupt-return
  FPU restore reads its PCB image. Its
  `requires_scheduler_service` flag is false, so a short-lived
  child neither fails nor is counted by the two-process
  scheduler benchmark acceptance gate at exit, exactly like the
  exempt service processes.
- `getppid` returns the recorded fork parent. A process the
  kernel loader created directly has no recorded parent and
  reports 1, matching Linux's init-parent convention.

## Errors

| Condition | Result |
|---|---|
| No current process | `ESRCH` (-3) |
| Process table full (8 processes) or PID space exhausted | `EAGAIN` (-11), decided before allocating |
| Non-user return address or stack pointer | `EINVAL` (-22) |
| Capability table exhausted (64 capabilities) | `EMFILE` (-24), granted child capabilities revoked |
| Address-space copy failure (frame exhaustion, invalid parent tree) | `ENOMEM` (-12), partial child destroyed, capabilities revoked |

No partial child is ever published, and a failed fork leaks
neither frames nor capabilities nor a process slot.

## Limits (unchanged boundaries)

- ~~No `clone`/`vfork` (still `ENOSYS`), no threads or TID
  semantics, and no `set_tid_address` interaction.~~ —
  superseded by D71 (`LINUX-L3-D71-CLONE-VFORK.md`):
  fork-equivalent `clone` (child stack, `CLONE_SETTLS`,
  parent/child settid, child cleartid) and `vfork` (parent
  parked until child exec/exit) landed; threads, a shared VM,
  and the `set_tid_address` syscall remain later gates.
  ~~No `wait4`/`waitid` and no zombie retention: a child exit
  frees its slot through the existing teardown and the exit
  status is lost until D69~~ — superseded by D69
  (`LINUX-L3-D69-WAIT4-ZOMBIE.md`): child exits are retained as
  zombies and `wait4` reaps them. There is still no `SIGCHLD`
  (no signals at all yet), and a child whose parent exits first
  keeps reporting the dead parent's PID from `getppid` — no
  reparenting to init yet.
- No syscall-frame parking, so the D67 blocking deviation
  stands: a pipe read/write that cannot progress returns
  `EAGAIN` with or without `O_NONBLOCK`, and console reads still
  wait in the dispatcher. Fork makes the retry pattern useful
  across processes (the counterpart can now be scheduled), but
  true blocking semantics wait for the parking work.
- The deep copy is bounded by the 64-frame per-process ownership
  limit and the 8-process table: a parent near the frame limit
  can fork only while enough physical frames remain for a second
  full copy, and at most seven children/siblings coexist with
  the boot processes. There is no copy-on-write to soften this.
- Kernel-owned objects outside the descriptor table are not
  inherited: IPC endpoints, GPU surfaces, and TheLevel resources
  stay owned by the parent PID. Descriptors and the cwd remain
  path-based, directory timestamps are still not updated, and
  there is no journaling, as before. AERA is not a completed
  desktop OS or physical-PC certified, and FerriFirm does not yet
  hand off to the kernel (Limine remains the boot path).

## Host verification (2026-12-24)

- Kernel workspace: 173/173 host tests passed (ABI 6, kernel
  122, linux-abi 12, QRE 33; baseline 165/165 at D67), including
  eight new tests: page-entry flag replication for writable/NX,
  executable, `PROT_NONE`, and intermediate-table entries;
  child-context construction (RAX 0, return RIP/RSP, selectors,
  register inheritance, RCX/R11 clobber values) and SYSRET
  RFLAGS sanitisation; descriptor-table inheritance (shared
  object/pipe identity, offset, cloexec/nonblock, path, holes,
  zeroed capabilities, pipe counts across both tables);
  shared-offset and `F_SETFL` updates spanning forked tables;
  `getppid` parent/init reporting; and the first-free-slot /
  table-full decision. The page-table deep copy itself is
  bare-metal-only (HHDM); it is not faked on the host and waits
  for the QEMU checklist below.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D68 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D67). ISO and QEMU were not run:
  QEMU is not installed in this environment and no large
  toolchain install was done. Fork behaviour is therefore
  host-tested only, not yet exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `fork` returns the child PID in the parent and 0 in the
      child; both resume at the instruction after the syscall
      with their registers and stack intact, and the child's
      `getpid` differs from the parent's while its `getppid`
      equals the parent's PID (the boot process reports 1).
- [ ] Memory isolation: a heap/stack/global write in the child
      after fork is invisible to the parent and vice versa,
      including a `PROT_NONE` page staying inaccessible and an
      executable page staying executable in the child.
- [ ] Shared pipe across fork: `pipe2` before fork, child writes
      to the write end, parent reads the bytes from the read end;
      EOF arrives only after every write end in both processes
      closes, and `EPIPE` after every read end closes.
- [ ] Shared file offset: parent opens a file and reads part of
      it, forks, the child reads the next bytes (not the same
      bytes), and the parent's following read continues after
      the child's; `lseek` in one is visible in the other.
- [ ] Cwd inheritance: `chdir` before fork, the child's
      `getcwd` and relative opens resolve in the same directory;
      a later `chdir` in the child does not move the parent.
- [ ] Descriptor independence: closing a descriptor in the child
      leaves the parent's open; `O_CLOEXEC` descriptors close on
      the child's `execve` while shared pipe ends survive it.
- [ ] Filling the 8-process table makes the next `fork` return
      `EAGAIN` with the parent unaffected, and a child exit frees
      a slot so a later fork succeeds again.
- [ ] `clone` and `vfork` still return `ENOSYS`. (`wait4` was
      implemented by D69 and `clone`/`vfork` by D71; see their
      checklists.)
