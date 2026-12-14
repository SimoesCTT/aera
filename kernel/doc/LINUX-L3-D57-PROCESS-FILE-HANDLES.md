# Linux L3 D57 — process-owned file and directory handles

D57 implements the D56 roadmap's next focus: persistent-VFS process-owned
file handles, including directory descriptors. It is a host-tested source
milestone. No QEMU guest run, bare-metal build, or physical-PC acceptance
is claimed for D57; the acceptance checklist below is for a future guest
fixture run.

## Descriptor model

- Each process owns a 16-entry descriptor table. Fds 0/1/2 start as
  implicit console (stdio) descriptors so `dup2`/`fcntl`/`close`/exec
  semantics apply uniformly; `openat`/`dup` allocate the lowest free slot.
- A descriptor records its kind (stdio/file/directory), resolved VFS path,
  access mode, `O_APPEND`/`O_NONBLOCK`/`O_LARGEFILE` status,
  per-descriptor `O_CLOEXEC`, offset (file position or directory cookie),
  and a holder-bound `ObjectType::File` capability for file/directory
  descriptors. Every operation revalidates that capability.
- Duplicates (`dup`, `dup2`, `dup3`, `F_DUPFD`, `F_DUPFD_CLOEXEC`) share
  the source's open file description identity (`object_id`): offset,
  `O_APPEND`, and `O_NONBLOCK` updates apply to all duplicates.
  `FD_CLOEXEC` is per-descriptor and is never shared. Independent opens
  get distinct identities and independent offsets.
- `execve` closes `O_CLOEXEC` descriptors and releases their
  capabilities; all other descriptors, including stdio and shared
  offsets, survive the image replacement.
- Process teardown clears the descriptor table before revoking the
  process's capabilities, so a reused PCB slot cannot observe stale
  descriptors.

## Implemented semantics

### openat

- Access mode plus `O_APPEND`, `O_CLOEXEC`, `O_NONBLOCK`, `O_DIRECTORY`,
  and `O_LARGEFILE` are supported. `O_NONBLOCK` is stored and reported;
  no blocking file operation exists yet for it to affect.
- Everything else — `O_CREAT`, `O_EXCL`, `O_TRUNC`, `O_NOCTTY`,
  `O_NOFOLLOW`, `O_PATH`, `O_DIRECT`, `O_SYNC`/`O_DSYNC`, unknown bits,
  and the reserved access mode 3 — is rejected with `EINVAL`. AERA has no
  file creation, truncation, or directory mutation yet, and unsupported
  requests are never silently ignored.
- Directories open read-only. A writable access mode on a directory is
  `EISDIR`; `O_DIRECTORY` on a regular file is `ENOTDIR`; a writable open
  of a read-only file is `EROFS`; an empty path is `ENOENT`.
- Relative paths resolve against `AT_FDCWD` (the VFS root; there is no
  per-process cwd yet) or a directory descriptor. Absolute paths ignore
  the dirfd entirely, including an invalid one. An invalid dirfd is
  `EBADF`; a file/stdio dirfd is `ENOTDIR`. Resolved paths are bounded by
  the 512-byte descriptor path buffer (`ENAMETOOLONG` beyond it).

### newfstatat / fstat

- `newfstatat` resolves paths exactly like `openat`.
  `AT_SYMLINK_NOFOLLOW` is accepted (FAT32 has no symlinks, so it has no
  effect). `AT_EMPTY_PATH` stats the dirfd itself; with `AT_FDCWD` it
  stats the root. An empty path without `AT_EMPTY_PATH` is `ENOENT`.
  Unknown flag bits are `EINVAL`.
- `fstat` works for file and directory descriptors. Console descriptors
  report a character device (`S_IFCHR | 0666`, `st_rdev` = `/dev/console`,
  size 0). Unknown descriptors are `EBADF`.

### getdents64

- Directory descriptors only; files and stdio return `ENOTDIR`.
- Records use the exact `linux_dirent64` layout: `d_ino`, `d_off` cookie
  (next entry index), `d_reclen`, `d_type` (`DT_REG`/`DT_DIR`), and a
  NUL-terminated name, 8-byte aligned with zero padding. The encoder and
  layout constants live in the `linux-abi` crate with host tests.
- `d_ino` comes from the VFS `DirectoryEntry.inode`: FAT32 exports its
  directory-entry identity, UDF exports its ICB location, and the ISO9660
  slice exports 0 until its driver exposes a stable inode.
- Partial buffers return whole records only. If the first record cannot
  fit, the result is `EINVAL`; at end of directory the result is 0. The
  shared descriptor offset advances only past records actually returned
  (plus unrepresentable entries skipped, e.g. non-ASCII short names).
  Each syscall stages at most 8 KiB; short returns resume from the
  cookie. `.`/`..` entries from FAT32 subdirectories are reported as on
  Linux.
- `lseek` on a directory supports `SEEK_SET` (rewind with 0, or position
  with a `d_off` cookie) and `SEEK_CUR`. `SEEK_END` on a directory is
  `EINVAL`. A cookie past the end reads as end-of-directory (0).

### read / write / lseek / fsync / close

- `read` on a directory is `EISDIR`. Console reads remain `EBADF` (no
  stdin source exists yet; D53–D55 behaviour preserved).
- `write` on a directory is `EISDIR`. Console writes go to the serial
  port only while the descriptor is still a writable stdio descriptor;
  after `close`/`dup2` replacement the table decides (file write,
  `EISDIR`, or `EBADF`). Duplicates of stdout/stderr also write to the
  console.
- `O_APPEND` writes position at the current EOF before every write.
  (At D57 the FAT32 writer could not grow files, so an append at EOF
  returned 0; D58 cluster allocation superseded that limit — appends
  now extend the file. See `LINUX-L3-D58-FAT32-FILE-GROWTH.md`.)
- `lseek` on console descriptors is `ESPIPE`. File `SEEK_SET`/`SEEK_CUR`/
  `SEEK_END` behave as before, with targets bounded to signed `off_t`.
- `fsync` flushes the root volume for file/directory descriptors;
  console descriptors return `EINVAL`.
- `close` works for every descriptor including stdio, releasing the file
  capability. Closing an unopened descriptor is `EBADF`.

### dup2 / dup3 / fcntl

- `dup2(old, new)` closes any descriptor previously at `new` (releasing
  its capability) after the duplicate's capability is granted, so a grant
  failure leaves the target intact. `dup2` with `old == new` returns
  `new` unchanged when `old` is valid. A `new` outside the 16-entry table
  is `EBADF`. The duplicate's `FD_CLOEXEC` is cleared.
- `dup3` additionally accepts `O_CLOEXEC`; other flag bits are `EINVAL`,
  and `old == new` is `EINVAL`.
- `fcntl` supports `F_GETFD`/`F_SETFD` (only `FD_CLOEXEC` may be set;
  other bits `EINVAL`), `F_GETFL` (access mode plus
  `O_APPEND`/`O_NONBLOCK`/`O_LARGEFILE`), `F_SETFL` (only `O_APPEND` and
  `O_NONBLOCK` are mutable, applied to the whole open file description;
  access-mode bits ignored, other bits `EINVAL`), and
  `F_DUPFD`/`F_DUPFD_CLOEXEC` (lowest free descriptor at or above the
  argument; argument outside the table is `EINVAL`, a full table is
  `EMFILE`). Unknown commands are `EINVAL`.

## Limits (unchanged boundaries)

- No `O_CREAT`/`O_TRUNC` or directory mutation
  (create/delete/rename/mkdir) yet. (File growth/cluster allocation
  landed in D58; at D57 writes were bounded to a file's existing size.)
- The cwd is still the VFS root for every process; there is no `chdir`
  state yet. Directory descriptors are the relative-lookup mechanism.
- The persistent root is FAT32 only, serialized for the BSP-only Ring-3
  scheduler. SMP filesystem concurrency is not claimed.
- Descriptor table capacity is 16 per process (`EMFILE` beyond it).
- No stdin source, pipes, sockets, file-backed `mmap`, or `clone`/fork
  descriptor inheritance yet.

## Host verification (2026-12-14)

- Kernel workspace: 104/104 host tests passed (ABI 6, kernel 56,
  linux-abi 9, QRE 33), including new tests for dirent64
  encoding/alignment/partial fit, open-flag and `F_SETFL` validation,
  dirfd path joining, dup shared offset/status vs per-descriptor
  CLOEXEC, exec CLOEXEC closing, and `F_DUPFD` minimum-slot selection.
- Galvin 3/3 and FerriFirm host subcrates 51/51 still pass; the D56
  consolidation verifier passes.
- Bare-metal build, ISO, and QEMU were not run: the
  `x86_64-unknown-none` target and QEMU are not installed in this
  environment and no large toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should verify,
in one boot, with serial markers:

- [ ] `openat(AT_FDCWD, "/", O_RDONLY|O_DIRECTORY|O_CLOEXEC)` succeeds;
      `getdents64` lists the fixture files with `DT_REG`/`DT_DIR`,
      non-zero `d_ino`, and cookies that resume correctly across a small
      (single-record) buffer; a too-small buffer returns `EINVAL`;
      end-of-directory returns 0; `lseek(fd, 0, SEEK_SET)` rewinds.
- [ ] Directory-relative `openat`/`newfstatat` through a subdirectory
      descriptor; absolute path with a bogus dirfd still succeeds;
      file dirfd returns `ENOTDIR`; invalid dirfd returns `EBADF`.
- [ ] `newfstatat(dirfd, "", AT_EMPTY_PATH)` stats the directory;
      empty path without the flag returns `ENOENT`.
- [ ] `O_DIRECTORY` on a file returns `ENOTDIR`; writable open of a
      directory and `read` on a directory return `EISDIR`;
      `O_CREAT`/`O_TRUNC` return `EINVAL`.
- [ ] `fstat` on file, directory, and fd 1 (character device).
- [ ] `dup2` onto an occupied descriptor and onto fd 1 (file receives
      subsequent writes); `dup3` same-fd `EINVAL`; shared offset across
      duplicates; independent offsets across separate opens.
- [ ] `fcntl` `F_GETFD`/`F_SETFD`, `F_GETFL`/`F_SETFL` (append visible
      through a duplicate), `F_DUPFD_CLOEXEC` minimum-slot behaviour.
- [ ] `O_APPEND` write positions at EOF and returns 0 without growing
      the file (until cluster allocation lands).
- [ ] `execve` closes `O_CLOEXEC` descriptors (`EBADF` afterwards in the
      new image) and preserves non-CLOEXEC descriptors and offsets.
- [ ] Inherited D53–D55 gates still pass in the same run.
