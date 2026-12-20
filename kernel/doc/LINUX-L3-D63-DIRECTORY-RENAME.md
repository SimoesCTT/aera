# Linux L3 D63 — directory rename

D63 implements the next directory-mutation slice after D62's
mkdir/rmdir, completing the rename family: `renameat2` (syscall
316, plus `renameat` 264 and legacy `rename` 82 against
`AT_FDCWD`, all from D61) now renames directories as well as
regular files on the persistent FAT32 root, within or across
existing directories. It is a host-tested source milestone. No
QEMU guest run or physical-PC acceptance is claimed for D63; the
acceptance checklist below is for a future guest fixture run.

## Implemented semantics

- Path resolution, flags, and naming are exactly D61's: each path
  resolves independently against its dirfd (`AT_FDCWD` is the VFS
  root), only `RENAME_NOREPLACE` is implemented
  (`RENAME_EXCHANGE`/`RENAME_WHITEOUT`/unknown flags are
  `EINVAL`, never silently ignored), and the new name must be a
  valid FAT 8.3 name (lower-case rendered upper-case; longer is
  `ENAMETOOLONG`, unrepresentable or reserved is `EINVAL`) —
  including when replacing an existing long-name directory, which
  is renamed onto by its 8.3 alias. Renaming a long-name
  directory to a different 8.3 name drops its validated LFN
  sequence. The renamed entry keeps the source entry's
  attributes, first cluster, size, and timestamps; only the name
  field changes.
- Same-directory directory renames are done in place (no free
  slot needed, so they succeed in a full directory) and the moved
  directory's `..` entry is unchanged. Cross-parent moves publish
  the entry into a free slot in the destination directory
  (deleted-slot reuse, terminator conversion with
  re-termination, or one-cluster growth of a full destination
  directory as in D59), then rewrite the moved directory's `..`
  entry to the new parent cluster (0 when the new parent is the
  root, per the FAT specification), then delete the source entry
  and its LFN sequence. Moving to and from the root is covered:
  `..` becomes 0 at the root and the real parent cluster below
  it, and `..` resolution follows the new parent afterwards.
- Renaming a directory into itself or its own subtree is
  `EINVAL`, matching Linux — including a destination parent that
  is the source directory itself or any descendant. Ancestry is
  determined by walking the destination parent's `..` chain to
  the root and refusing if the source cluster appears: resolved
  paths may still contain `.`/`..` components and
  long-name/short-name alias spellings (dirfd-relative paths are
  joined onto the descriptor's root path before the FAT layer,
  but not normalised), so comparing path text would be unsound,
  while `..` entries are the same parent pointers path
  resolution itself follows. Renaming a node onto itself (the
  same entry under any case or long-name spelling, including an
  LFN node's 8.3 alias) remains a no-op success, even with
  `RENAME_NOREPLACE` or a read-only attribute, as in D61.
- Replace semantics follow Linux: an existing empty directory
  destination is replaced — its entry slot is reused, its LFN
  sequence deleted, and its whole cluster chain freed (FAT
  mirroring and FSInfo invalidation honoured, D58), so replacing
  never needs a free slot or directory growth. An existing
  non-empty directory destination is `ENOTEMPTY` (the same errno
  as D62 `rmdir`; Linux also permits `EEXIST` here), which also
  covers renaming a directory onto its own ancestor. With
  `RENAME_NOREPLACE` any existing destination is `EEXIST` and
  nothing changes. A directory renamed onto a regular file is
  `ENOTDIR`; a regular file renamed onto a directory remains
  `EISDIR` (D61), whether or not the directory is empty.
- Errors: missing source or destination parent `ENOENT`; a
  destination parent that is a file `ENOTDIR`; the root (`/`) as
  source or destination and a final `.`/`..` component on either
  side `EINVAL` (consistent with D62 `rmdir`; this supersedes
  D61's `EISDIR` for the root, and empty paths are `ENOENT`).
  A trailing slash is accepted for directories on either side,
  as on Linux; on a regular file it is `ENOTDIR`, or `EISDIR`
  when a file is renamed onto a directory path with a trailing
  slash (D61 behaviour preserved).
- A read-only-attribute source, replaced destination, source
  parent, or destination parent is `EROFS`, matching the
  D58–D62 write policy on this volume (Linux would allow the
  rename when the directories are writable; FAT32 here has no
  directory permission bits to consult). D63 extends D61, which
  checked only the source and replaced destination, to the
  parent directories as D62 mkdir/rmdir do — for file renames as
  well as directory renames. Parent attributes are read from the
  parents' real directory entries (looked up via their `..`
  entries), not from any `.`/`..` entry path resolution landed
  on, so a read-only parent is refused however the path spells
  it. The root has no entry and is never read-only in this
  slice.
- Ordering is publish-first, as D61: the renamed entry is
  written, a moved directory's `..` entry is fixed up, and only
  then are the old entry, either LFN sequence, and the replaced
  chain touched, so a crash or I/O error mid-rename can only
  leave a duplicate entry (with a stale `..` if it lands between
  publishing and the fix-up) or orphaned LFN entries/clusters
  for a filesystem check; the directory and its contents stay
  reachable under at least one name throughout and a live entry
  never points at freed storage. Everything is pre-validated
  before the first persistent change: both parent chains, the
  source and replaced-destination chains, both LFN sequences,
  both entries, the moved directory's `.`/`..` entries (`.` must
  name itself, `..` the old parent), the replaced directory's
  emptiness, the own-subtree check, and space for
  destination-directory growth (`ENOSPC` leaves the volume
  byte-identical). Cyclic chains are refused unchanged, as are
  chains that merge into the source or a parent directory
  (merged chains share a tail cluster), so freeing a replaced
  chain can never free the source or a parent. Directory chains
  are never shrunk when a subdirectory moves out.

## Limits (unchanged boundaries)

- Still no long-name creation (superseded by D64; see
  `LINUX-L3-D64-LONG-NAME-CREATION.md`) or per-process cwd.
  Directory-entry timestamps are not updated.
- Descriptors are path-based in this slice, so a descriptor
  opened on a directory before a rename still resolves the old
  path afterwards (`ENOENT`, or a new node created at that path)
  rather than following the renamed directory. Linux keeps the
  inode; inode-based open-file descriptions are a later gate.
- No journaling: a crash or I/O error mid-rename can leave a
  duplicate entry (possibly with a stale `..`), or orphaned LFN
  entries/clusters, reclaimable by a filesystem check; published
  entries never expose stale data.
- The persistent root is FAT32 only, serialized for the BSP-only
  Ring-3 scheduler. SMP filesystem concurrency is not claimed.
  AERA is not a completed desktop OS or physical-PC certified,
  and FerriFirm does not yet hand off to the kernel (Limine
  remains the boot path).

## Host verification (2026-12-19)

- Kernel workspace: 137/137 host tests passed (ABI 6, kernel 89,
  linux-abi 9, QRE 33), including six new in-memory-volume FAT32
  tests: same-directory directory rename in place (trailing
  slash accepted, contents and `..` preserved, onto itself a
  no-op, works in a full directory), cross-parent moves with
  `..` fix-up including to/from the root (`..` = 0) and `..`
  resolution following the new parent, replacing an empty
  destination directory (multi-cluster chain freed in both
  mirrored FATs, `RENAME_NOREPLACE` refused unchanged,
  cross-parent replace fixing `..`), failure cases leaving the
  volume byte-identical (own subtree, non-empty/ancestor
  destination `ENOTEMPTY`, directory onto file `ENOTDIR`, file
  onto directory `EISDIR`, root/`.`/`..` `EINVAL`, read-only
  source/destination/parents `EROFS` for directory and file
  renames, long/reserved destination names, cyclic source and
  destination chains), LFN directory renamed dropping its LFN
  sequence (onto itself by alias a no-op; replaced LFN
  destination deleted by alias), and cross-parent rename into a
  full destination directory growing it (or `ENOSPC`
  byte-identical with no free cluster). The D61 rename failure
  test was updated for the superseded semantics (directory
  rename now succeeds; the root is `EINVAL`).
- Galvin (3/3) and FerriFirm subcrates (51/51,
  `cargo +stable test --target x86_64-unknown-linux-gnu`) and
  the D56 consolidation verifier were re-run for D63 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D62). ISO and QEMU were not run:
  QEMU is not installed in this environment and no large
  toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `mkdirat` a directory, create and write a file inside,
      `renameat2` the directory within the root, then the old
      name returns `ENOENT` and the file reads back byte-exact
      under the new name, including after a reboot (post-QEMU
      host disk verification).
- [ ] Dirfd-relative `renameat` moves a directory into a
      subdirectory and back to the root; `..` from inside the
      moved directory resolves to the new parent each time.
- [ ] Renaming a directory onto an empty directory replaces it;
      onto a non-empty directory returns `ENOTEMPTY`;
      `RENAME_NOREPLACE` onto an empty directory returns
      `EEXIST`; all changing nothing on failure.
- [ ] Renaming a directory into its own subtree returns
      `EINVAL`, a directory onto a file `ENOTDIR`, a file onto a
      directory `EISDIR`, and an invalid destination name
      `EINVAL` (long destination names are D64), changing
      nothing.
- [ ] A long-name directory on the test disk renames to an 8.3
      name and both FAT copies agree afterwards on the mirrored
      volume.
- [ ] Inherited D53–D62 gates still pass in the same run.
