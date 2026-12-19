# Linux L3 D61 — renameat2 for regular files

D61 implements the next directory-mutation slice after D60's
`unlinkat`: `renameat2` (syscall 316, plus `renameat` 264 and the
legacy `rename` 82 against `AT_FDCWD`) renames a regular file on the
persistent FAT32 root, within or across existing directories. It is a
host-tested source milestone. No QEMU guest run, bare-metal build, or
physical-PC acceptance is claimed for D61; the acceptance checklist
below is for a future guest fixture run.

## Implemented semantics

- `renameat2(olddirfd, old, newdirfd, new, flags)` renames a regular
  file. Each path resolves independently: absolute paths ignore their
  dirfd, `AT_FDCWD` is the VFS root (the only cwd in this slice), and
  a directory descriptor supplies the base — the same resolution as
  `openat`/`unlinkat` (D57/D60). `renameat` is the same operation
  with no flags; legacy `rename(old, new)` uses `AT_FDCWD` for both.
- Flags: only `RENAME_NOREPLACE` (1) is implemented.
  `RENAME_EXCHANGE`, `RENAME_WHITEOUT`, and unknown flags are
  `EINVAL`; they are never silently ignored.
- The new name must be a valid FAT 8.3 name (the D59 creation rule:
  lower-case rendered upper-case; longer than 8.3 is
  `ENAMETOOLONG`, unrepresentable or reserved names are `EINVAL`) —
  including when replacing an existing long-name file, which is
  renamed onto by its 8.3 alias. Renaming a long-name file to an 8.3
  name drops its validated LFN sequence. The renamed entry keeps the
  source entry's attributes, first cluster, size, and timestamps;
  only the name field changes.
- Replace semantics follow Linux: an existing regular-file
  destination is replaced — its entry slot is reused for the renamed
  file, its LFN sequence is deleted, and its whole cluster chain is
  freed (FAT mirroring and FSInfo invalidation honoured, D58) — so
  replacing never needs a free slot or directory growth. With
  `RENAME_NOREPLACE` an existing destination is `EEXIST` and nothing
  changes. Renaming a file onto itself (the same entry under any
  case or long-name spelling) is a no-op success.
- Same-directory renames are done in place (no free slot needed, so
  they succeed in a full directory). Cross-directory renames publish
  the entry into a free slot in the destination directory, reusing a
  deleted slot or converting and re-terminating the terminator, and
  grow a full destination directory by one cluster (D59 growth), or
  fail with `ENOSPC` unchanged.
- Ordering is publish-first: the renamed entry is written before the
  old entry, either LFN sequence, or the replaced chain is touched,
  so a crash or I/O error mid-rename can only leave a duplicate entry
  or orphaned LFN entries/clusters (reclaimable by a filesystem
  check); the file's data stays reachable under at least one name
  throughout and a live entry never points at freed storage. Both
  cluster chains and both LFN sequences are validated before the
  first persistent change, so a corrupt volume (for example a cyclic
  source or destination chain) is refused with the volume
  byte-identical.
- Errors: missing source, missing destination parent `ENOENT`; a
  destination parent that is a file `ENOTDIR`; a directory source or
  destination (including `/`) `EISDIR` — directory rename is a later
  gate (superseded by D63, see `LINUX-L3-D63-DIRECTORY-RENAME.md`:
  directories rename, the root is `EINVAL`, and read-only parent
  directories are also `EROFS`); a trailing slash on a regular file
  `ENOTDIR`, on a directory `EISDIR` (D63 accepts it for
  directories); `.`/`..` as either final component `EINVAL`; empty
  paths `ENOENT`. A read-only-attribute source, or a read-only destination
  being replaced, is `EROFS`, matching the D58–D60 write policy on
  this volume (Linux would allow the rename when the directories are
  writable; FAT32 here has no directory permission bits to consult).
  Directory chains are never shrunk when a file moves out.

## Limits (unchanged boundaries)

- Still no mkdir/rmdir (superseded by D62, see
  `LINUX-L3-D62-MKDIR-RMDIR.md`), directory rename (superseded by
  D63, see `LINUX-L3-D63-DIRECTORY-RENAME.md`), or long-name
  creation.
  Directory-entry timestamps are not updated.
- Descriptors are path-based in this slice, so a descriptor opened
  before a rename still resolves the old path afterwards (`ENOENT`,
  or a new file created at that path) rather than following the
  renamed file. Linux keeps the inode; inode-based open-file
  descriptions are a later gate.
- No journaling: a crash or I/O error mid-rename can leave a
  duplicate entry or orphaned LFN entries/clusters, reclaimable by a
  filesystem check; published entries never expose stale data.
- The persistent root is FAT32 only, serialized for the BSP-only
  Ring-3 scheduler. SMP filesystem concurrency is not claimed. AERA
  is not a completed desktop OS or physical-PC certified, and
  FerriFirm does not yet hand off to the kernel (Limine remains the
  boot path).

## Host verification (2026-12-17)

- Kernel workspace: 125/125 host tests passed (ABI 6, kernel 77,
  linux-abi 9, QRE 33), including five new in-memory-volume FAT32
  tests: same-directory in-place rename (including onto itself and
  in a full directory), cross-directory rename with destination
  directory growth, replace freeing the destination chain in both
  mirrored FATs with `RENAME_NOREPLACE` refused unchanged, LFN
  source dropped and replaced LFN sequence deleted, and failure
  cases leaving the volume byte-identical (including cyclic source
  and destination chains). The linux-abi syscall-number contract
  test now covers `rename` (82), `renameat` (264), `renameat2`
  (316), and the `RENAME_*` flags. The D60 unlink path now shares
  the chain/LFN validation and freeing helpers with rename; its
  tests pass unchanged.
- Galvin and FerriFirm host tests and the D56 consolidation verifier
  were re-run for D61 (results in the daily checkpoint).
- Bare-metal build, ISO, and QEMU were not run: the
  `x86_64-unknown-none` target and QEMU are not installed in this
  environment and no large toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] Create, write, close, `renameat2` within the root, then the old
      name returns `ENOENT` and the new name reads back byte-exact,
      including after a reboot (post-QEMU host disk verification).
- [ ] Dirfd-relative `renameat` moves a file into a subdirectory and
      back; legacy `rename` works against the root cwd.
- [ ] Renaming onto an existing file replaces it (destination data
      gone, source data under the destination name);
      `RENAME_NOREPLACE` on the same pair returns `EEXIST` changing
      nothing; `RENAME_EXCHANGE` returns `EINVAL`.
- [ ] Renaming a directory returns `EISDIR` (superseded by D63:
      directory rename succeeds; see its checklist), a missing
      source
      `ENOENT`, and a long destination name `ENAMETOOLONG`, changing
      nothing.
- [ ] A long-name file on the test disk renames to an 8.3 name and
      both FAT copies agree afterwards on the mirrored volume.
- [ ] Inherited D53–D60 gates still pass in the same run.
