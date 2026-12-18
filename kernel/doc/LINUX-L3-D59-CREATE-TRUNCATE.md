# Linux L3 D59 — O_CREAT/O_EXCL/O_TRUNC directory mutation (first slice)

D59 implements the first directory-mutation slice after D58's FAT32 file
growth: `openat` can now create a new regular file and truncate an
existing one on the persistent FAT32 root. It is a host-tested source
milestone. No QEMU guest run, bare-metal build, or physical-PC
acceptance is claimed for D59; the acceptance checklist below is for a
future guest fixture run.

## Implemented semantics

- `O_CREAT` on a missing path creates an empty regular file in an
  existing parent directory (absolute, `AT_FDCWD`-relative, and
  dirfd-relative paths all work through the D57 resolution). The new
  descriptor is usable immediately; writes grow the file via D58.
- `O_CREAT|O_EXCL` on an existing node (file or directory, any case)
  fails with `EEXIST` and changes nothing. `O_EXCL` without `O_CREAT`
  is accepted and has no effect, as on Linux for regular files.
- `O_TRUNC` on an existing regular file truncates it to zero length and
  frees its whole cluster chain, regardless of access mode (Linux
  behaviour). A read-only-attribute file is `EROFS`; `O_TRUNC` on a
  directory opened read-only is ignored, and a writable open of a
  directory remains `EISDIR`. `O_CREAT|O_TRUNC` on a missing path just
  creates the empty file.
- Creation writes a FAT 8.3 short entry only (archive attribute, no
  cluster, size 0, zero timestamps — the filesystem layer has no wall
  clock yet). Lower-case names are rendered upper-case, matching FAT
  case-insensitive lookup. A name exceeding 8.3 fails with
  `ENAMETOOLONG`; characters 8.3 cannot represent, and reserved device
  names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`),
  fail with `EINVAL`. Existing long-name files stay readable; creating
  long names is a later slice. A name colliding with an existing short
  or long name in any case is `EEXIST`.
- The entry reuses the first deleted slot, or converts the
  end-of-directory terminator — re-terminating the directory at the
  following slot first, so undefined stale bytes past the old
  terminator can never become visible entries. A completely full
  directory grows by one zeroed cluster (marked end-of-chain and zeroed
  before linking, FAT mirroring and FSInfo invalidation as in D58), or
  fails with `ENOSPC` leaving the volume unchanged.
- Truncate publishes the directory entry (size 0, first cluster 0)
  before freeing any cluster, so a crash mid-truncate can only orphan
  clusters; a live entry never points at freed storage. The chain is
  fully validated before the first persistent change. Truncating an
  empty or preallocated-but-empty file frees any chain it holds.
- Ordering in `openat`: the descriptor slot is reserved before any
  filesystem mutation, so `EMFILE` never creates or truncates a file;
  type and read-only checks run before `O_TRUNC` mutates anything.
  `O_CREAT|O_DIRECTORY` on a missing path is `ENOTDIR` and creates
  nothing. The openat mode argument is not plumbed through: FAT32 has
  no Unix permission bits to apply it to. `O_CREAT`/`O_EXCL`/`O_TRUNC`
  are open-time actions and are not reported by `F_GETFL`.

## Limits (unchanged boundaries)

- Still no unlink/delete (superseded by D60, see
  `LINUX-L3-D60-UNLINK.md`), rename, mkdir/rmdir, or long-name
  creation.
  Directory-entry timestamps are not updated.
- No journaling: a crash or I/O error mid-create/mid-truncate can leave
  an orphaned directory cluster or orphaned file clusters, reclaimable
  by a filesystem check; published entries never expose stale data.
- The persistent root is FAT32 only, serialized for the BSP-only Ring-3
  scheduler. SMP filesystem concurrency is not claimed. AERA is not a
  completed desktop OS or physical-PC certified, and FerriFirm does not
  yet hand off to the kernel (Limine remains the boot path).

## Host verification (2026-12-15)

- Kernel workspace: 115/115 host tests passed (ABI 6, kernel 67,
  linux-abi 9, QRE 33), including five new in-memory-volume FAT32 tests:
  create-then-grow (root, lower-case, and subdirectory), create failures
  leaving the volume byte-identical, deleted-slot reuse with terminator
  re-termination hiding stale entries, full-directory growth and its
  `ENOSPC` failure, and truncate freeing the chain in both mirrored
  FATs with regrowth afterwards. The linux-abi open-flag contract test
  now covers `O_CREAT`/`O_EXCL`/`O_TRUNC` parsing and their absence
  from `F_GETFL` status flags.
- Galvin and FerriFirm host tests and the D56 consolidation verifier
  were re-run for D59 (results in the daily checkpoint).
- Bare-metal build, ISO, and QEMU were not run: the
  `x86_64-unknown-none` target and QEMU are not installed in this
  environment and no large toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should verify,
in one boot, with serial markers:

- [ ] `openat(O_CREAT|O_WRONLY)` creates a file; write, close, reopen,
      and read back byte-exact, including after a reboot (post-QEMU
      host disk verification).
- [ ] `O_CREAT|O_EXCL` on the created file returns `EEXIST`;
      dirfd-relative creation lands in the subdirectory.
- [ ] `O_TRUNC` empties a grown file (`fstat` size and `st_blocks` drop
      to 0) and the freed clusters are reusable by a later growth.
- [ ] Creating in a full directory grows it; both FAT copies agree
      after create/truncate on the mirrored test volume.
- [ ] A name longer than 8.3 returns `ENAMETOOLONG` and creates nothing.
- [ ] Inherited D53–D58 gates still pass in the same run.
