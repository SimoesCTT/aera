# Linux L3 D65 — per-process working directory

D65 (2026-12-21, host-tested source milestone; no QEMU run
claimed) gives each Linux process its own working directory on
the persistent FAT32 root, replacing the fixed VFS-root cwd that
D57–D64 used for `AT_FDCWD`. `chdir`, `fchdir`, and `getcwd` are
implemented, and every relative path in the Linux layer now
resolves against the process cwd.

## Semantics

- Each process starts with cwd `/`. The cwd is preserved across
  `execve` and cleared on teardown, as on Linux. There is no
  fork/clone yet, so no inheritance case exists to honour.
- `chdir(path)` (syscall 80) resolves `path` against the current
  cwd (absolute paths ignore it) and requires an existing
  directory: a regular file is `ENOTDIR`, a missing path or an
  empty path is `ENOENT`, a path past the 512-byte Linux-layer
  cap is `ENAMETOOLONG`. A failed `chdir` leaves the cwd
  unchanged.
- `fchdir(fd)` (syscall 81) requires an open directory
  descriptor: a file or console descriptor is `ENOTDIR`, anything
  else `EBADF`. The directory is not re-stat'ed, matching Linux:
  `fchdir` to a since-removed directory succeeds (see Limits).
- `getcwd(buf, size)` (syscall 79) writes the cwd plus a NUL
  terminator and returns the length including the terminator, as
  the Linux syscall does. `size` 0 is `EINVAL`, a `size` too
  small for path plus terminator is `ERANGE` (nothing written),
  and only the bytes actually written are validated in user
  memory (`EFAULT` for a bad buffer).
- The stored cwd is the normalised absolute path: duplicate
  slashes and `.` components collapse, `..` pops the previous
  component (staying at the root), and a trailing slash is
  dropped except for the root itself. The volume has no symbolic
  links, so textual normalisation names the same directory the
  filesystem walk reaches, and `getcwd` reports the logical
  directory with the spelling used to reach it (long name or 8.3
  alias, case as typed).
- Relative resolution against the cwd now applies uniformly:
  `openat`/`unlinkat`/`mkdirat`/`renameat2`/`newfstatat` with
  `AT_FDCWD` (including `AT_EMPTY_PATH` stat of the cwd itself),
  the legacy `unlink`/`mkdir`/`rmdir`/`rename` syscalls,
  `readlink`, and relative `execve` paths (absolute paths,
  including the loader's `/bin/...` aliases, pass through
  unchanged). Directory descriptors still supply their own base,
  and absolute paths still ignore any dirfd.

## Limits (unchanged boundaries)

- The cwd is path-based, like the descriptor table: renaming or
  removing the cwd or an ancestor leaves the stored path stale,
  so later relative lookups resolve the stored path again
  (`ENOENT`, or a new directory created at that path) rather than
  following the moved directory. Linux keeps the inode;
  inode-based cwd/descriptor identity is a later gate. For the
  same reason `getcwd` can report a path that no longer exists
  instead of Linux's `ENOENT` for a disconnected cwd.
- The Linux path layer still caps a whole path at 512 bytes, so
  a deep cwd plus a long relative name can be `ENAMETOOLONG` at
  that layer even when each part fits alone.
- Directory-entry timestamps are still not updated (the
  filesystem layer has no wall clock yet). No journaling, as
  before. The persistent root is FAT32 only, serialized for the
  BSP-only Ring-3 scheduler; SMP filesystem concurrency is not
  claimed. AERA is not a completed desktop OS or physical-PC
  certified, and FerriFirm does not yet hand off to the kernel
  (Limine remains the boot path).

## Host verification (2026-12-21)

- Kernel workspace: 148/148 host tests passed (ABI 6, kernel 98,
  linux-abi 11, QRE 33; baseline 144/144 at D64), including four
  new tests: cwd path normalisation (duplicate slashes, `.`,
  `..` including past the root, trailing slash, relative-path
  `EINVAL`, `ENAMETOOLONG`, and a path that only fits after `..`
  collapses) and `getcwd` encoding (length including terminator,
  exact fit, `ERANGE` one byte short, `EINVAL` for size 0) in
  the linux-abi crate, plus cwd state starting at the root,
  normalising on set, and staying unchanged on a failed set in
  the kernel crate. Syscall numbers 79/80/81 are asserted in the
  linux-abi contract test.
- Galvin (3/3), FerriFirm subcrates (51/51), and the D56
  consolidation verifier were re-run for D65 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D64). ISO and QEMU were not run:
  QEMU is not installed in this environment and no large
  toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `getcwd` at start reports `/`; `chdir` into a subdirectory
      (by long name and by 8.3 alias) makes relative
      `openat`/`newfstatat`/`mkdirat`/`unlinkat` resolve inside
      it, and `getcwd` reports the normalised path.
- [ ] `chdir("..")`, `chdir(".")`, `chdir("/")`, and `chdir` with
      duplicate slashes/trailing slash land where Linux lands;
      `chdir` to a file is `ENOTDIR`, to a missing path `ENOENT`,
      and a failed `chdir` leaves `getcwd` unchanged.
- [ ] `fchdir` on a directory descriptor moves the cwd;
      `fchdir` on a file/console descriptor is `ENOTDIR` and on a
      closed descriptor `EBADF`.
- [ ] `getcwd` with size 0 is `EINVAL`, one byte short is
      `ERANGE` with the buffer untouched, and exact fit returns
      the length including the NUL.
- [ ] The cwd survives `execve` (the new image's `getcwd` and
      relative opens still resolve in the same directory), and a
      relative `execve` path loads from the cwd.
- [ ] Legacy `mkdir`/`rmdir`/`rename`/`unlink` and `readlink`
      resolve relative paths against the cwd, not the root.
