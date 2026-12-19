# Linux L3 D62 — mkdir/rmdir

D62 implements the next directory-mutation slice after D61's
`renameat2`: `mkdirat` (syscall 258, plus legacy `mkdir` 83 against
`AT_FDCWD`) creates a subdirectory on the persistent FAT32 root, and
`unlinkat` with `AT_REMOVEDIR` (plus legacy `rmdir` 84) removes an
empty directory. It is a host-tested source milestone. No QEMU guest
run or physical-PC acceptance is claimed for D62;
the acceptance checklist below is for a future guest fixture run.

## Implemented semantics

### mkdir

- `mkdirat(dirfd, path, mode)` creates a subdirectory in an existing
  parent directory. The path resolves exactly as `openat`/`unlinkat`
  (D57/D60): absolute paths ignore the dirfd, `AT_FDCWD` is the VFS
  root (the only cwd in this slice), and a directory descriptor
  supplies the base. Legacy `mkdir(path, mode)` uses `AT_FDCWD`.
  The mode argument is not plumbed through: FAT32 has no Unix
  permission bits to apply it to (as with `openat`).
- The new name must be a valid FAT 8.3 name (the D59/D61 creation
  rule: lower-case rendered upper-case; longer than 8.3 is
  `ENAMETOOLONG`, unrepresentable or reserved names such as `CON`
  are `EINVAL`). Long-name creation remains a later gate; existing
  long-name directories remain readable and removable (below).
- Errors: an existing node under any case or long name is `EEXIST`
  — including `.`/`..` as the final component and the root itself
  (`/`), matching Linux. A missing parent is `ENOENT`, a parent
  that is a regular file `ENOTDIR`, an empty path `ENOENT`. A
  trailing slash is accepted, as on Linux. A read-only-attribute
  parent directory is `EROFS`, matching the D58–D61 write policy on
  this volume (FAT32 here has no directory permission bits to
  consult; the read-only attribute is the only write-protect signal
  the volume carries).
- One cluster is allocated for the new directory, marked
  end-of-chain in every mirrored FAT (or only the active FAT on a
  non-mirrored volume, D58), zeroed, and given `.` (pointing to
  itself) and `..` (pointing to the parent, or 0 when the parent is
  the root, per the FAT specification) entries. The parent entry —
  directory attribute, first cluster, size 0, zero timestamps (the
  filesystem layer has no wall clock yet) — is published last into a
  reused deleted slot, a converted and re-terminated terminator
  slot, or a freshly grown parent cluster (D59 growth). The
  clusters needed for the new directory and any parent growth are
  counted before the first persistent change, so `ENOSPC` (even
  with a full parent and only one free cluster) leaves the volume
  byte-identical. Ordering is publish-last: a crash or I/O error
  mid-mkdir can only orphan clusters or leave a grown-but-empty
  parent cluster, never publish a directory entry pointing at stale
  bytes. FSInfo free-count invalidation is honoured (D58).

### rmdir

- `unlinkat(dirfd, path, AT_REMOVEDIR)` and legacy `rmdir(path)`
  remove an empty directory: its short entry and any validated
  preceding LFN sequence are marked deleted entry-first (D60
  ordering, including LFN sequences spanning a directory-cluster
  boundary), then its whole cluster chain is freed with FAT
  mirroring and FSInfo invalidation honoured. Plain `unlinkat`
  without `AT_REMOVEDIR` on a directory is still `EISDIR` (D60),
  and unknown `unlinkat` flags are still `EINVAL`, never silently
  ignored.
- Only `.`/`..` live entries may remain inside; deleted slots are
  fine. Any other live entry — including an orphan LFN sequence or
  a volume label, where emptiness is not provable — is
  `ENOTEMPTY`. A regular file is `ENOTDIR` (with or without a
  trailing slash; a trailing slash on the directory itself is
  accepted, as on Linux), a missing path `ENOENT`, an empty path
  `ENOENT`. The root (`/`) and a final `.`/`..` component are
  `EINVAL`, matching Linux `rmdir` on `.`/`..` (Linux reports
  `EBUSY`/`EINVAL` for the root depending on the filesystem; this
  slice uses `EINVAL` for both). A read-only-attribute directory or
  parent directory is `EROFS`, matching D58–D61 write policy.
- The directory's whole cluster chain, its LFN slots, its entry,
  and its emptiness are all validated before the first persistent
  change, so a corrupt volume (for example a cyclic directory
  chain) or a non-empty directory is refused with the volume
  byte-identical. Directory chains are never shrunk when a
  subdirectory is removed from a parent.

## Limits (unchanged boundaries)

- Still no directory rename (superseded by D63, see
  `LINUX-L3-D63-DIRECTORY-RENAME.md`), long-name creation, or
  per-process cwd. Directory-entry timestamps are not updated.
- Descriptors are path-based in this slice, so a descriptor opened
  on a directory before `rmdir` still resolves the old path
  afterwards (`ENOENT`, or a new directory created at that path)
  rather than following the removed directory. Linux keeps the
  inode; inode-based open-file descriptions are a later gate.
- No journaling: a crash or I/O error mid-mkdir/mid-rmdir can leave
  orphaned clusters or LFN entries, reclaimable by a filesystem
  check; published entries never expose stale data and live entries
  never point at freed storage.
- The persistent root is FAT32 only, serialized for the BSP-only
  Ring-3 scheduler. SMP filesystem concurrency is not claimed. AERA
  is not a completed desktop OS or physical-PC certified, and
  FerriFirm does not yet hand off to the kernel (Limine remains the
  boot path).

## Host verification (2026-12-18)

- Kernel workspace: 131/131 host tests passed (ABI 6, kernel 83,
  linux-abi 9, QRE 33), including six new in-memory-volume FAT32
  tests: mkdir creates a usable nested directory (`.`/`..` correct
  including the root-parent 0, file creation inside, `..`
  resolution, trailing slash), mkdir failures leaving the volume
  byte-identical (including `ENOSPC` with no free cluster and a
  read-only parent), mkdir growing a full parent directory (and
  `ENOSPC` unchanged when only one of the two needed clusters is
  free), rmdir removing an empty directory and freeing single- and
  multi-cluster chains in both mirrored FATs, rmdir removing a
  long-name directory with its LFN sequence, and rmdir failures
  leaving the volume byte-identical (non-empty, file, root,
  `.`/`..`, read-only directory/parent, orphan LFN inside, cyclic
  chain). The linux-abi syscall-number contract test now covers
  `mkdir` (83), `rmdir` (84), and `mkdirat` (258).
- Galvin and FerriFirm host tests and the D56 consolidation verifier
  were re-run for D62 (results in the daily checkpoint).
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21 build
  --release -p aera-kernel --target x86_64-unknown-none --locked`,
  target directory outside the tree; 37 pre-existing warnings, none
  in the D62 files). ISO and QEMU were not run: QEMU is not
  installed in this environment and no large toolchain install was
  done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `mkdirat` in the root, create and write a file inside the new
      directory, read it back byte-exact, including after a reboot
      (post-QEMU host disk verification); `getdents64` on the new
      directory lists `.` and `..`.
- [ ] Dirfd-relative `mkdirat` nests a directory inside a
      subdirectory; legacy `mkdir` works against the root cwd;
      `mkdir` on an existing name returns `EEXIST` and on a long
      name `ENAMETOOLONG`, changing nothing.
- [ ] `rmdir` on the non-empty directory returns `ENOTEMPTY`;
      after unlinking the file inside, `unlinkat` with
      `AT_REMOVEDIR` (and legacy `rmdir`) removes it, the name
      returns `ENOENT`, and both FAT copies agree afterwards on the
      mirrored volume.
- [ ] `rmdir` on a regular file returns `ENOTDIR`, plain
      `unlinkat` on a directory `EISDIR`, `rmdir("/")` and
      `rmdir(".")` `EINVAL`, and an unknown `unlinkat` flag
      `EINVAL`, changing nothing.
- [ ] A long-name empty directory on the test disk is removed by
      its long name with its LFN sequence.
- [ ] Inherited D53–D61 gates still pass in the same run.
