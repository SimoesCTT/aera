# Linux L3 D67 — pipes

D67 (2026-12-23, host-tested source milestone; no QEMU run
claimed) is the second terminal/shell slice after D66 console
stdin: `pipe2` (syscall 293, plus legacy `pipe` 22 with flags 0)
creates a bounded in-kernel pipe whose read and write ends are
ordinary process descriptors, so the whole D57 descriptor
machinery — `dup`/`dup2`/`dup3`, `fcntl`, `close`, execve
`O_CLOEXEC` closing, teardown cleanup — applies to them. The byte
ring and slot table live in `kernel/src/pipe.rs`; fork, which
lets a shell hand pipe ends to children, landed as D68 (see
`LINUX-L3-D68-FORK.md`).

## Semantics

- `pipe2` installs the read end and write end at the two lowest
  free descriptors and writes them as `int[2]`; the output array
  is validated before anything is created, so a bad pointer is
  `EFAULT` and leaks neither a pipe nor descriptors. Both
  descriptor slots are reserved before allocation, so a table
  with fewer than two free slots is `EMFILE` and allocates
  nothing. At most 16 pipes exist at once; past that `pipe2` is
  `ENFILE`. `O_CLOEXEC` and `O_NONBLOCK` apply to both ends; any
  other flag — including `O_DIRECT`, which selects packet mode on
  Linux — is `EINVAL`, never silently ignored.
- Each pipe buffers 16 KiB (Linux defaults to 64 KiB; there is no
  `F_SETPIPE_SZ` yet, so the capacity is fixed). The read end is
  `O_RDONLY`, the write end `O_WRONLY`, as reported by `F_GETFL`
  together with `O_NONBLOCK`; `F_SETFL` toggles `O_NONBLOCK` for
  the shared open file description (duplicates included) and
  accepts-and-drops `O_APPEND`, which has no meaning on a pipe.
  Reading the write end or writing the read end is `EBADF`, as is
  any closed or out-of-table descriptor. Zero-length reads and
  writes return 0 without consuming or producing anything.
- How many ends are open is counted from the descriptor tables of
  every process, never stored as a reference count, so every way
  an end can appear or disappear — `dup` family, `close`, `dup2`
  replacement, execve `O_CLOEXEC` closing, process teardown —
  adjusts the counts by construction. A pipe slot whose ends have
  all closed is reclaimed by the next `pipe2`; pipe ids are never
  reused, so a stale descriptor can never alias a later pipe.
- `read` returns buffered bytes at once (at most what is there,
  short reads included). An empty pipe whose write ends are all
  closed is end-of-file: `read` returns 0, after any buffered
  bytes have been drained. `write` with no read end open anywhere
  is `EPIPE`; there are no signals yet, so no `SIGPIPE` is
  delivered and the writer is not killed — it sees the error
  return only, as with `SIGPIPE` ignored on Linux.
  **Superseded by D72:** the write now generates `SIGPIPE`
  (default disposition terminates the writer; `SIG_IGN` or
  blocked returns `EPIPE`); see `LINUX-L3-D72-SIGNALS.md`.
- Writes of at most `PIPE_BUF` (4096) bytes are atomic: they land
  whole or not at all. Larger writes are partial when space runs
  out, returning the byte count that landed. The syscall layer
  stages at most 4096 bytes per `read`/`write` call (the existing
  D57 staging bound), so a single call never moves more than
  `PIPE_BUF` bytes; larger transfers complete across calls, as
  partial writes already require callers to handle.
- Blocking policy, decided against the scheduler: the D66
  dispatcher wait (`sti; hlt; cli` outside the process-manager
  lock) only helps when an interrupt produces the awaited data,
  as the keyboard IRQ does for console stdin. No interrupt
  produces pipe data, and the process holding the other end
  cannot be scheduled while a waiting syscall frame monopolises
  the BSP — timer preemption switches Ring-3 frames only, and a
  Linux syscall frame cannot be parked yet. Waiting would
  therefore deadlock, not block: a reader waiting for a writer
  that can never run, or a writer waiting for a reader in the
  same process. D67 instead returns `EAGAIN` for a pipe read or
  write that cannot make progress immediately, whether or not
  `O_NONBLOCK` is set. That is a deliberate, documented deviation
  from Linux blocking semantics, chosen over pretending to block.
  Returning to Ring 3 lets timer preemption run the counterpart
  process, so a caller that retries on `EAGAIN` can still make
  progress; a caller that treats `EAGAIN` as fatal on a blocking
  descriptor will fail instead of waiting. Parking Linux syscall
  frames on a wait queue — part of the fork/clone gate — is the
  proper fix and will restore true blocking semantics.
  **Superseded by D70 (2026-12-26):** blocking pipe reads/writes
  now park in the scheduler and retry on data/space/last-end
  close; only `O_NONBLOCK` is `EAGAIN`. See
  `LINUX-L3-D70-SYSCALL-PARKING.md`.
- `fstat` (and `newfstatat` with `AT_EMPTY_PATH`) reports a pipe
  end as `S_IFIFO | 0600`, both ends sharing one inode (the pipe
  id), size 0, block size `PIPE_BUF`. `lseek` on a pipe end is
  `ESPIPE`; `fsync` is `EINVAL`; `getdents64` and `fchdir` on a
  pipe end are `ENOTDIR`; a pipe descriptor used as a dirfd is
  `ENOTDIR`. Pipe ends carry capabilities like file descriptors
  and are validated on every use.

## Limits (unchanged boundaries)

- Superseded by D70: true blocking pipe I/O now parks (see
  above); empty reads and full/atomic-blocked writes block
  unless `O_NONBLOCK` is set. No `poll`/`select`/`epoll` readiness, no packet
  mode (`O_DIRECT`), no `F_GETPIPE_SZ`/`F_SETPIPE_SZ`, no named
  FIFOs (`mkfifo`), and ~~no signals, so no `SIGPIPE`~~ —
  superseded by D72 (`LINUX-L3-D72-SIGNALS.md`), which
  generates `SIGPIPE` on a readerless write.
- Superseded by D68: `fork` now hands pipe ends to a child with
  shared open descriptions, so a shell pipeline can span
  processes. `clone`/`vfork` remain `ENOSYS`. At most 16 pipes
  and 16 descriptors per process bound how many pipelines can
  exist at once.
- Descriptors and the cwd remain path-based for files, directory
  timestamps are still not updated, and there is no journaling,
  as before. AERA is not a completed desktop OS or physical-PC
  certified, and FerriFirm does not yet hand off to the kernel
  (Limine remains the boot path).

## Host verification (2026-12-23)

- Kernel workspace: 165/165 host tests passed (ABI 6, kernel
  114, linux-abi 12, QRE 33; baseline 155/155 at D66), including
  ten new tests: six pipe-buffer/table tests (FIFO order across
  the ring wrap, short reads leaving the remainder, `PIPE_BUF`
  atomicity, partial writes past `PIPE_BUF`, the capacity
  contract, table allocate/lookup/free/reuse with non-reused
  ids), three descriptor-layer tests (two-slot reservation and
  the one-free-slot `EMFILE` condition, end counts following
  descriptor entries including duplicates through the EOF/EPIPE
  conditions, pipe-end access mode/`F_GETFL` flags/`O_CLOEXEC`
  exec closing), and one linux-abi `pipe2` flag-contract test.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D67 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D66). ISO and QEMU
  were not run: QEMU is not installed in this environment and no
  large toolchain install was done. Pipe behaviour is therefore
  host-tested only, not yet exercised in a guest.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `pipe2` returns the two lowest free descriptors; bytes
      written to the write end read back in order from the read
      end, including across the 16 KiB ring wrap.
- [ ] Closing the write end makes a drained read return 0 (EOF),
      and a duplicate of the write end keeps EOF away until it
      too is closed.
- [ ] Closing every read end makes `write` return `EPIPE`
      without killing the writer. (Since D72 the default
      disposition kills the writer with `SIGPIPE`; `EPIPE`
      alone is the `SIG_IGN`/blocked outcome.)
- [ ] An empty read and a full-pipe `PIPE_BUF` write return
      `EAGAIN` (with and without `O_NONBLOCK`, per the D67
      deviation), and a retry after the counterpart runs
      succeeds.
- [ ] `O_CLOEXEC` ends are closed by execve and non-CLOEXEC ends
      survive it with buffered bytes intact; `dup2` of a pipe end
      onto fd 0/1 works.
- [ ] `pipe2` with an invalid flag is `EINVAL`, with a bad output
      pointer is `EFAULT` creating nothing, and with fewer than
      two free descriptors is `EMFILE` creating nothing.
- [ ] `fstat` on both ends reports `S_IFIFO` with one shared
      inode; `lseek` is `ESPIPE`; reading the write end and
      writing the read end are `EBADF`.
