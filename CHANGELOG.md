# Changelog

## Unreleased

### Changed

- Documentation framing (2026-12-17): root and kernel READMEs now lead
  with who AERA is for (systems builders), state honest maturity up front
  (bootable research software — not a finished desktop OS, not
  physical-PC certified, Limine boot, FerriFirm handoff pending, D57–D61
  host-tested with no QEMU run claimed), and present the test counts
  (kernel 125/125, Galvin 3/3, FerriFirm 51/51, D56 verifier PASS) as the
  proof table. No code change.

### Added

- D75 shell first slice (`aera-sh`): a new workspace crate
  (`kernel/shell/`) with a pure allocation-free `no_std`
  core — line parsing (single/double quotes, backslash
  escapes, `#` comments at token start), built-in
  classification/validation, fixed `PATH=/bin` command
  resolution, `wait4` status decoding — and a freestanding
  binary on raw Linux x86-64 syscalls: `aera$ ` prompt,
  buffered console line input, built-ins `cd` (bare `cd`
  to `/`; no home-directory model yet), `pwd`,
  `exit [0-255]` (bare `exit` uses the last status), and
  `help`, and external commands through
  `fork`/`execve`/`wait4` with argv as typed and the fixed
  environment `PATH=/bin`, `TERM=aera`. Caps: 512-byte
  line, 32 tokens, 256-byte resolved path, fixed BSS
  buffers. No pipes, redirection, job control, globbing,
  variables, history, or termios, and no signal handlers
  are installed yet. The kernel gained the execve alias
  `/bin/aera-sh` → `/AERASH.ELF`; the shell builds as a
  static `ET_EXEC` image in the shape the loader accepts
  but is not installed on any disk image and no boot path
  launches it yet. The kernel linker script moved from
  the workspace `.cargo/config.toml` into
  `kernel/kernel/build.rs` so each bare-metal binary
  passes its own script. Host-tested (kernel workspace
  242/242); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D75-SHELL.md`.
- D74 execve argv/envp stack packing: `execve` copies
  argv/envp out of the old address space into bounded
  kernel staging before loading, so an unreadable array
  entry or string byte is `EFAULT` and an over-cap vector
  (64 argv / 64 envp entries, 1536 total string bytes) is
  `E2BIG`, both leaving the old image intact; the old
  empty-vectors-only `ENOSYS` limit is superseded. NULL or
  empty argv becomes `argc == 1` with `argv[0] == ""`, as
  on current Linux, and NULL envp is an empty environment.
  The new image's initial stack is the Linux x86-64 layout
  (argc, argv + NULL, envp + NULL, auxv, zero padding,
  strings at the top) with entry `rsp` 16-byte aligned
  above a 1024-byte reserve on the one stack page; auxv
  carries only genuinely known values (`AT_PHDR`/
  `AT_PHENT`/`AT_PHNUM` when the phdr table is mapped,
  `AT_PAGESZ`, `AT_ENTRY`, plus `AT_BASE` and the private
  lifecycle tag on the dynamic path — no invented uid or
  `AT_RANDOM` entries). The D45/D55 interpreter fixtures
  walk argc/argv/envp generically instead of assuming
  auxv at `rsp+24`, with regenerated `.bin` fixtures.
  Host-tested (kernel workspace 226/226); no QEMU run
  claimed. See `kernel/doc/LINUX-L3-D74-EXECVE-ARGV-ENVP.md`.
- D73 signal handler delivery: `rt_sigaction` accepts
  handler dispositions carrying `SA_RESTORER` with a
  user-range restorer (Linux x86-64 requires it);
  `SA_RESTART`/`SA_NODEFER`/`SA_RESETHAND`/`SA_SIGINFO`/
  `SA_NOCLDWAIT` each have their Linux effect,
  `SA_NOCLDSTOP` is stored with no observable effect yet,
  and `SA_ONSTACK`/unknown flag bits are `EINVAL`, never
  silently ignored. Delivery builds the real Linux-layout
  560-byte `rt_sigframe` (restorer pretcode, `ucontext`/
  `gregs`, `uc_sigmask`, `siginfo` with recorded `si_pid`)
  below the red zone, at the syscall-return point for the
  running process and at dispatch for a Ready/parked/
  preempted one, lowest-numbered pending caught signal
  first, signal blocked during the handler unless
  `SA_NODEFER` (plus `sa_mask`). FPU/SIMD state is
  preserved kernel-side on a bounded depth-4 stash, never
  restored from a user image. `rt_sigreturn` (15) restores
  only a validated frame (user-range mapped-executable
  RIP, writable stack, RFLAGS sanitised to arithmetic
  flags plus IF, mask sanitised, selectors never from the
  frame); a forged frame or an unbuildable frame on the
  syscall-return path terminates the process with
  `SIGSEGV`. A blocking wait4/pipe/console call
  interrupted by a caught signal returns `EINTR` after the
  handler or retries under `SA_RESTART` with nothing
  transferred twice; caught `SIGCHLD`/`SIGPIPE`/`SIGINT`/
  `SIGCONT` deliver, a vfork parent is not woken early,
  fork inherits handlers and execve resets them. Host-tested
  (kernel workspace 219/219); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D73-SIGNAL-HANDLERS.md`.
- D72 signals (first slice): per-process pending/blocked
  masks, dispositions, and stopped flag with Linux fork
  inheritance (blocked/dispositions inherited, pending
  empty) and execve reset (blocked/pending preserved,
  `SIG_IGN` stays, other dispositions reset to `SIG_DFL`).
  `rt_sigaction` (13) and `rt_sigprocmask` (14) accept only
  `SIG_DFL`/`SIG_IGN` — a handler address is `EINVAL`,
  never stored, because handler-frame delivery with
  `rt_sigreturn` is not implemented yet — with
  `sigsetsize == 8`, pointers validated before any change,
  and `SIGKILL`/`SIGSTOP` uncatchable/unblockable. `kill`
  (62) covers `pid > 0`, signal 0–31 (group/broadcast forms
  `EINVAL`, no process groups; unknown PID `ESRCH`; no
  `EPERM`, single-user). The Linux default-action table
  for 1–31 applies, including core signals with no
  `WCOREDUMP` bit (no core dumps) and a minimal stopped
  state resumed by `SIGCONT` (always, even blocked/
  ignored). `SIGCHLD` is generated at child exit honouring
  the recorded exit signal (`SIG_IGN`/`SA_NOCLDWAIT`
  parents auto-reap; 0-signal children still retained for
  `wait4`), `SIGPIPE` on a readerless pipe write, and
  console Ctrl-C `SIGINT` to the reader; signal deaths
  report `WIFSIGNALED`/`WTERMSIG`. No handlers, so no
  `EINTR` yet. Host-tested (kernel workspace 211/211); no
  QEMU run claimed. See `kernel/doc/LINUX-L3-D72-SIGNALS.md`.
- D71 clone (fork-equivalent first slice) and vfork: `clone`
  (56) creates the exact D68 fork child (deep-copied address
  space, shared descriptors/offsets/pipe ends, inherited
  cwd/brk/mmap cursor/FPU) with an optional child stack,
  `CLONE_SETTLS` FS base, `CLONE_PARENT_SETTID` /
  `CLONE_CHILD_SETTID` PID writes (parent pointer validated
  before creating anything; child write into the copied space
  before publication), `CLONE_CHILD_CLEARTID` clearing at
  teardown before the space is destroyed (no futex wake yet),
  and a recorded exit signal (0 or `SIGCHLD`; no delivery
  yet, 0-signal children still retained for `wait4`).
  Sharing/thread/namespace flags, `CLONE_VFORK`, other exit
  signals, and unknown bits are `EINVAL` with no child.
  `vfork` (58) creates the same deep-copy child (not a shared
  address space — stronger than Linux) and parks the parent
  in `VforkWait` until the child execve's successfully or
  exits/tears down, resuming after the syscall with the child
  PID, never retrying; a failed execve keeps it parked, and a
  pre-commit park failure returns the child PID unparked.
  Host-tested (kernel workspace 200/200); no QEMU run claimed.
  See `kernel/doc/LINUX-L3-D71-CLONE-VFORK.md`.
- D70 syscall-frame parking / wait queues: a blocking Linux
  syscall that cannot progress parks the process in the
  scheduler (`LinuxWaitReason`: `ChildWait`, `PipeRead`,
  `PipeWrite`, `ConsoleRead`) and retries the whole `syscall`
  instruction when the counterpart event wakes it — child
  zombification for `wait4` (specific-PID waits are not woken
  by siblings), pipe data/space/last-end close for pipe
  read/write (EOF/`EPIPE` on retry), queued keyboard input for
  console stdin — retiring the D67/D69 `EAGAIN` blocking
  deviation and the D66 dispatcher console wait.
  `O_NONBLOCK`/`WNOHANG` unchanged; exactly one wait mechanism
  may be armed (audit-enforced); fork/execve/teardown clear
  wait state; unsatisfiable waiters deadlock in idle as on
  Linux. Host-tested (kernel workspace 192/192); no QEMU run
  claimed. See `kernel/doc/LINUX-L3-D70-SYSCALL-PARKING.md`.
- D69 wait4 and zombie retention: `exit`/`exit_group` (231, as
  exit; no threads yet) record the masked exit status before any
  finalizer redirect, and a child with a live recorded parent is
  retained as a zombie at teardown — address space, descriptors
  (pipe ends included, so EOF is not delayed), capabilities, and
  kernel stack already released, slot held against fork, never
  schedulable — until `wait4` (61) reaps it by specific PID or
  any child, writing the `WEXITSTATUS` status and a zeroed
  144-byte `rusage`. Only `WNOHANG` is supported (other options
  and process-group PIDs are `EINVAL`), no matching child is
  `ECHILD`, a bad status/rusage pointer is `EFAULT` with the
  zombie retained, orphans free immediately, and an exiting
  process frees its zombie children (no reparenting yet).
  Blocking wait with only live children returns `EAGAIN`, the
  D67 deviation; syscall-frame parking is deferred to D70.
  Host-tested (kernel workspace 185/185); no QEMU run claimed.
  See `kernel/doc/LINUX-L3-D69-WAIT4-ZOMBIE.md`.
- D68 fork first slice: `fork` (syscall 57) duplicates the
  current Linux process with a deep-copied address space (no
  copy-on-write; leaf flags replicated exactly, including
  `PROT_NONE`), an exact descriptor-table copy with fresh
  child-PID capabilities so file offsets and pipe ends are
  shared with the parent (shared-offset/`F_SETFL` updates now
  span every process table), inherited cwd/brk/mmap cursor/FS
  base/live FPU image, and a recorded parent PID reported by
  the new `getppid` (110). The child resumes Ready at the
  SYSCALL return address with RAX 0; the parent returns the
  child PID. Table-full/PID exhaustion is `EAGAIN` before
  allocating, capability exhaustion `EMFILE` with rollback,
  address-space copy failure `ENOMEM`; no partial child is
  published. `clone`/`vfork`/`wait4` stay `ENOSYS` and child
  exit status is lost until D69. Host-tested (kernel workspace
  173/173); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D68-FORK.md`.
- D67 pipes: `pipe2` (syscall 293, plus legacy `pipe` 22)
  creates a bounded 16 KiB in-kernel pipe whose read/write ends
  are ordinary descriptors — `dup`/`dup2`/`dup3`, `fcntl`,
  `close`, execve `O_CLOEXEC`, and teardown semantics apply,
  with open-end counts derived from the descriptor tables. EOF
  when every write end closes, `EPIPE` when every read end
  closes (no `SIGPIPE` yet), `PIPE_BUF`-atomic writes, partial
  writes past `PIPE_BUF`, invalid flags `EINVAL`, bad output
  pointer `EFAULT` and fewer than two free descriptors
  `EMFILE`, both creating nothing. A read/write that cannot
  progress returns `EAGAIN` with or without `O_NONBLOCK`: a
  dispatcher wait would deadlock, since no interrupt produces
  pipe data and the counterpart process cannot be scheduled
  while the frame waits. Host-tested (kernel workspace
  165/165); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D67-PIPES.md`.
- D66 console stdin: `read` on fd 0 (and duplicates) returns
  canonical lines from the PS/2 keyboard queue instead of
  `EBADF`, through a fixed line discipline with serial echo —
  Backspace/DEL, Ctrl-W, and Ctrl-U edit the pending line,
  Ctrl-C discards it (no signals yet), Ctrl-D flushes a partial
  line or queues a one-shot EOF, and a read returns at most one
  line. Blocking reads wait in the syscall dispatcher
  (`sti; hlt; cli`, outside the process-manager lock; the reader
  stays Running on the BSP until a line completes), while
  `O_NONBLOCK` reads return `EAGAIN`. Host-tested (kernel
  workspace 155/155); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D66-CONSOLE-STDIN.md`.

- D65 per-process working directory: `chdir` (80), `fchdir`
  (81), and `getcwd` (79) on the persistent FAT32 root; each
  process starts at `/`, the cwd is preserved across `execve`,
  and `AT_FDCWD` plus every other relative path (legacy
  `unlink`/`mkdir`/`rmdir`/`rename`, `readlink`, relative
  `execve`) resolves against the process cwd instead of the
  fixed VFS root. The stored cwd is the normalised absolute
  path (`.`/`..`/duplicate slashes and trailing slash collapse);
  a failed `chdir` leaves it unchanged, `chdir` to a file is
  `ENOTDIR`, `fchdir` on a non-directory is `ENOTDIR`/`EBADF`,
  and `getcwd` returns the length including the NUL with
  `EINVAL` for size 0 and `ERANGE` when too small. Host-tested
  (kernel workspace 148/148); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D65-PER-PROCESS-CWD.md`.
- D64 long-name creation: `O_CREAT`, `mkdirat`, and `renameat2`
  destinations now accept VFAT long names (up to 255 UTF-16
  units) on the persistent FAT32 root, publishing an LFN entry
  sequence plus a deterministic generated 8.3 alias (`~n`
  collision-checked against short entries, volume labels, and
  existing long names); 8.3 names keep short-only entries.
  Contiguous slot-run allocation with re-termination,
  multi-cluster directory growth with `ENOSPC` pre-counted
  byte-identical, rename reusing a replaced destination's or
  source's LFN sequence tail when long enough, invalid/reserved
  names `EINVAL`, past 255 units `ENAMETOOLONG`. Host-tested
  (kernel workspace 144/144); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D64-LONG-NAME-CREATION.md`.
- D63 directory rename: `renameat2` (plus `renameat` and legacy
  `rename`) now renames directories within/across existing
  directories on the persistent FAT32 root, completing the rename
  family — same-directory in place, cross-parent publish-first
  with the moved directory's `..` entry fixed up (0 for a root
  parent), renaming into its own subtree `EINVAL`,
  empty-directory destination replacement freeing its chain and
  deleting its LFN sequence, non-empty destination `ENOTEMPTY`,
  directory onto file `ENOTDIR`, file onto directory `EISDIR`,
  root/`.`/`..` `EINVAL`, read-only source/destination/parents
  `EROFS`. Host-tested (kernel workspace 137/137); no QEMU run
  claimed. See `kernel/doc/LINUX-L3-D63-DIRECTORY-RENAME.md`.
- D62 mkdir/rmdir: `mkdirat` (syscall 258, plus legacy `mkdir` 83)
  creates a subdirectory on the persistent FAT32 root — 8.3 name,
  one allocated zeroed cluster with `.`/`..` entries (`..` = 0 for
  a root parent), parent entry published last, full-parent growth,
  `ENOSPC` pre-counted unchanged — and `unlinkat` with
  `AT_REMOVEDIR` (plus legacy `rmdir` 84) removes an empty
  directory entry-first, deleting its LFN sequence and freeing its
  chain; non-empty `ENOTEMPTY`, file `ENOTDIR`, root/`.`/`..`
  `EINVAL`, read-only `EROFS`. Host-tested (kernel workspace
  131/131); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D62-MKDIR-RMDIR.md`.
- D61 rename: `renameat2` (syscall 316, plus `renameat` 264 and legacy
  `rename` 82) renames regular files within/across existing
  directories on the persistent FAT32 root — 8.3 destination names,
  Linux replace semantics (destination slot reused, its LFN sequence
  deleted and chain freed), `RENAME_NOREPLACE` honoured,
  `RENAME_EXCHANGE`/`RENAME_WHITEOUT` rejected, publish-first
  ordering; directories are `EISDIR`, read-only files `EROFS`.
  Host-tested (kernel workspace 125/125); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D61-RENAME.md`.
- D60 unlink: `unlinkat` (syscall 263, plus legacy `unlink` 87) deletes
  regular files on the persistent FAT32 root — short entry and its
  validated preceding LFN sequence marked deleted entry-first, whole
  cluster chain freed, FAT mirroring/FSInfo honoured; directories are
  `EISDIR`, read-only files `EROFS`, `AT_REMOVEDIR` rejected until
  rmdir lands. Host-tested (kernel workspace 120/120); no QEMU run
  claimed. See `kernel/doc/LINUX-L3-D60-UNLINK.md`.
- D59 first directory-mutation slice: `O_CREAT` (with `O_EXCL`) creates
  regular files in existing directories (FAT 8.3 entries, deleted-slot
  reuse, terminator re-termination, full-directory cluster growth) and
  `O_TRUNC` truncates existing regular files, freeing their cluster
  chains. Host-tested (kernel workspace 115/115); no QEMU run claimed.
  See `kernel/doc/LINUX-L3-D59-CREATE-TRUNCATE.md`.
- D58 FAT32 cluster allocation and file growth: writes crossing EOF extend
  existing regular files (`O_APPEND` grows files), empty files gain a first
  cluster, sparse gaps are zero-filled, growth is all-or-nothing against
  free space (`ENOSPC`/`EFBIG` before any change), FAT mirroring/FSInfo
  handling is honoured, and the directory entry is published last.
  Host-tested (kernel workspace 110/110); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D58-FAT32-FILE-GROWTH.md`.
- D57 process-owned file and directory handles: directory descriptors with
  `getdents64`, directory-relative `openat`/`newfstatat`, `AT_EMPTY_PATH`,
  `fstat`, `dup2`/`dup3`, `fcntl` descriptor/status flags,
  `O_APPEND`/`O_CLOEXEC`/`O_NONBLOCK`/`O_DIRECTORY`/`O_LARGEFILE`,
  exec-time CLOEXEC closing, and VFS directory-entry inodes. Host-tested
  (kernel workspace 104/104); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D57-PROCESS-FILE-HANDLES.md`.

- First public AERA OS source release, consolidating the D56 kernel workspace,
  FerriFirm firmware, Galvin package-management components, QRE, project
  documentation, evidence, and artwork.
- AERA OS Source-Available Licence 1.0 and plain-language licensing summary.
- Repository banner, contribution guide, security policy, and issue templates.

### Fixed

- Galvin now maps only current AERA `CapRights` bits into
  `aera_cap_rights`; extended Galvin capability bits no longer leak into the
  kernel rights field.
- Galvin installer rejects undefined capability bits before policy, signature,
  or kernel-bridge processing.

### Verification

- Kernel workspace: 98 host tests passed.
- Galvin workspace: 3 host tests passed.
- FerriFirm host subcrates: 51 tests passed.
- D56 consolidation verifier passed.
- D57: kernel workspace 104/104 host tests; Galvin 3/3; FerriFirm subcrates
  51/51; D56 verifier passed. Bare-metal/QEMU not run for D57.
- D58: kernel workspace 110/110 host tests (six new FAT32 growth tests);
  Galvin/FerriFirm/D56 verifier re-run recorded in the daily checkpoint.
  Bare-metal/QEMU not run for D58.
