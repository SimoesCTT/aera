# Linux L3 D60 — unlinkat for regular files

D60 implements the next directory-mutation slice after D59's
`O_CREAT`/`O_TRUNC`: `unlinkat` (syscall 263, plus the legacy `unlink`
87 against `AT_FDCWD`) deletes a regular file on the persistent FAT32
root. It is a host-tested source milestone. No QEMU guest run,
bare-metal build, or physical-PC acceptance is claimed for D60; the
acceptance checklist below is for a future guest fixture run.

## Implemented semantics

- `unlinkat(dirfd, path, 0)` deletes a regular file. Absolute paths
  ignore the dirfd, `AT_FDCWD` is the VFS root (the only cwd in this
  slice), and a directory descriptor supplies the base — the same
  resolution as `openat`/`newfstatat` (D57). The legacy `unlink(path)`
  syscall is the same operation against `AT_FDCWD`.
- Flags must be zero. `AT_REMOVEDIR` (directory removal) and unknown
  flags are `EINVAL` until rmdir lands; they are never silently
  ignored.
- Deletion marks the short directory entry deleted (first byte
  `0xE5`, slot reusable by D59 creation), marks every entry of the
  validated preceding LFN sequence deleted — including a sequence
  spanning a sector or directory-cluster boundary — and frees the
  file's whole cluster chain, honouring FAT mirroring vs active-only
  FAT updates and FSInfo free-count invalidation (D58). Only an LFN
  sequence that validated against the short entry is deleted with it;
  orphan or corrupt LFN entries are left alone.
- Ordering is entry-first: the short entry is marked deleted before
  the LFN entries and before any cluster is freed, so a crash or I/O
  error mid-unlink can only orphan LFN entries or clusters (reclaimable
  by a filesystem check); a live entry never points at freed storage.
  The whole cluster chain and the LFN slots are validated before the
  first persistent change, so a corrupt volume (for example a cyclic
  chain) is refused with the volume byte-identical.
- Errors: missing path or missing parent `ENOENT`; a directory
  (including `/` and a trailing-slash directory path) `EISDIR`; a
  trailing slash on a regular file `ENOTDIR`; `.`/`..` as the final
  component `EINVAL`; empty path `ENOENT`. A read-only-attribute file
  is `EROFS`, matching the D58/D59 write policy on this volume (Linux
  would allow the unlink when the directory is writable; FAT32 here
  has no directory permission bits to consult). The directory chain is
  never shrunk when its last file is deleted.

## Limits (unchanged boundaries)

- Still no mkdir/rmdir or long-name creation. Directory-entry
  timestamps are not updated. (Rename landed in D61; see
  `LINUX-L3-D61-RENAME.md`.)
- Descriptors are path-based in this slice, so unlinking a file that
  is still open does not keep its data alive for that descriptor:
  later reads/writes through it resolve the path again (`ENOENT`, or
  a new file created at the same path). Linux keeps the inode alive
  until the last descriptor closes; inode-based open-file
  descriptions are a later gate.
- No journaling: a crash or I/O error mid-unlink can leave orphaned
  LFN entries or orphaned clusters, reclaimable by a filesystem
  check; published entries never expose stale data.
- The persistent root is FAT32 only, serialized for the BSP-only
  Ring-3 scheduler. SMP filesystem concurrency is not claimed. AERA
  is not a completed desktop OS or physical-PC certified, and
  FerriFirm does not yet hand off to the kernel (Limine remains the
  boot path).

## Host verification (2026-12-16)

- Kernel workspace: 120/120 host tests passed (ABI 6, kernel 72,
  linux-abi 9, QRE 33), including five new in-memory-volume FAT32
  tests: unlink freeing a grown chain in both mirrored FATs with
  name recreation in the deleted slot, LFN-sequence deletion with
  the short entry, an LFN sequence spanning a directory-cluster
  boundary, failure cases leaving the volume byte-identical
  (including a cyclic chain), and empty/subdirectory file deletion.
  The linux-abi syscall-number contract test now covers `unlink`
  (87), `unlinkat` (263), and `AT_REMOVEDIR`.
- Galvin and FerriFirm host tests and the D56 consolidation verifier
  were re-run for D60 (results in the daily checkpoint).
- Bare-metal build, ISO, and QEMU were not run: the
  `x86_64-unknown-none` target and QEMU are not installed in this
  environment and no large toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] Create, write, close, `unlinkat`, then `openat` returns
      `ENOENT`; recreating the same name and writing reads back
      byte-exact, including after a reboot (post-QEMU host disk
      verification).
- [ ] Dirfd-relative `unlinkat` deletes inside the subdirectory;
      legacy `unlink` deletes against the root cwd.
- [ ] `unlinkat` on a directory returns `EISDIR`, on a missing path
      `ENOENT`, and with `AT_REMOVEDIR` `EINVAL`, deleting nothing.
- [ ] A long-name file on the test disk unlinks by its long name and
      both FAT copies agree afterwards on the mirrored volume.
- [ ] Freed clusters are reusable by a later file growth.
- [ ] Inherited D53–D59 gates still pass in the same run.
