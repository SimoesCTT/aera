# Linux L3 D64 — long-name creation

D64 implements long-file-name (LFN) creation on the persistent
FAT32 root, the next directory-mutation slice after D63's
directory rename. `openat` with `O_CREAT` (D59), `mkdirat` (D62),
and `renameat2` destinations (D61/D63) now accept long names,
generating a proper VFAT LFN entry sequence plus a generated 8.3
alias, instead of the previous `ENAMETOOLONG`/`EINVAL` for
anything past 8.3. Existing LFN reading, unlink, rmdir, and
rename-drop behaviour is unchanged. It is a host-tested source
milestone. No QEMU guest run or physical-PC acceptance is claimed
for D64; the acceptance checklist below is for a future guest
fixture run.

## Implemented semantics

- Name classification comes first. A name that fits FAT 8.3 keeps
  the D59–D63 short-only entry exactly (lower-case rendered
  upper-case, no LFN sequence) — including spellings 8.3 already
  accepted, such as a trailing dot with an empty extension
  (`FILE.` creates `FILE`). Anything else is validated as a VFAT
  long name: at most 255 UTF-16 units (longer is
  `ENAMETOOLONG`); no control characters, none of
  `" * : < > ? \ |`, no trailing space or dot, and no reserved
  DOS device stem (`CON`/`PRN`/`AUX`/`NUL`/`COM1`–`COM9`/
  `LPT1`–`LPT9`, case-insensitive, stem before the first dot) even
  with an extension or long suffix — those are `EINVAL`.
  Leading-dot names such as `.hidden` are valid long names, as
  are spaces, multiple dots, and non-ASCII (including
  surrogate-pair) names, which round-trip through the LFN
  sequence and `getdents64`.
- The generated 8.3 alias is deterministic. Base and extension
  split at the last dot (no extension when the dot is the first
  character or the extension is empty); each part is upper-cased
  and cleaned to 8.3-valid characters only, dropping spaces,
  punctuation 8.3 cannot hold, and non-ASCII (an empty cleaned
  base becomes `_`). The alias base is the cleaned base truncated
  to leave room for a `~n` suffix (n = 1, 2, …), plus the first
  three cleaned extension characters: `Quarterly Report
  2026.txt` becomes `QUARTE~1.TXT`. Each candidate is
  collision-checked against every live short entry in the
  destination directory (including `.`/`..` entries and volume
  labels) and against existing long names (rendered `NAME.EXT`,
  ASCII case-insensitive), so lookup by long name or alias stays
  unambiguous. For rename, the source and replaced-destination
  records are excluded from the collision check — their names
  disappear in the same operation, which also lets a rename keep
  its alias.
- An LFN record needs a contiguous run of `lfn_entries + 1`
  directory slots, where `lfn_entries = ceil((utf16_len + 1) /
  13)` (terminator included, at most 20). A slot is free when
  deleted (0xE5), the end-of-directory terminator (0x00), or any
  slot after the terminator (undefined bytes); runs may cross
  sector and cluster boundaries. When the run consumes the
  terminator, the slot after the run is re-terminated before
  publishing. When no run fits, the directory grows by
  `ceil(count / slots_per_cluster)` clusters (directory growth is
  now multi-cluster; single-cluster growth is unchanged for
  existing callers). If the trailing partial run contains the
  terminator, the grown run starts there and spans into the new
  clusters, so published entries never sit past a terminator.
  Growth clusters are pre-counted against free space before any
  persistent change — for `mkdirat` including the new directory's
  own cluster — so `ENOSPC` leaves the volume byte-identical.
- LFN entry bytes follow VFAT: physical order is descending
  sequence numbers, the first physical entry carries the 0x40
  last-entry flag, attribute 0x0F, type byte 0, the checksum of
  the 11-byte alias, first-cluster field 0, UTF-16LE units at
  positions [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30], a
  0x0000 terminator after the name, and 0xFFFF padding after
  that.
- Publish ordering is as in D59–D63: re-terminate first when
  needed, write the LFN entries, then the short entry last, so
  the name appears atomically under its long name and a crash can
  only orphan LFN entries. `mkdirat` still initialises the new
  directory cluster (`.`/`..`) before publishing the parent
  LFN-plus-short record. Rename still publishes first, fixes a
  moved directory's `..` entry (cross-parent), then deletes the
  source entry and LFN sequence, deletes the replaced
  destination entry and LFN sequence, and frees the replaced
  chain last.
- Rename slot strategy: when a reusable LFN sequence exists —
  the replaced destination's, or (same-parent, no destination)
  the source's — and it is at least as long as the new sequence
  needs, its tail is reused: new LFN entries go into the last
  needed slots, the short entry into that record's slot, then
  the excess earlier LFN slots are marked deleted (a crash
  before that deletion still reads the new name, because the new
  last-flagged entry restarts LFN decoding and orphans the
  excess). Otherwise a fresh contiguous run is allocated in the
  destination directory, growing it if needed with pre-counted
  `ENOSPC` atomicity; the live source/destination slots are never
  part of a fresh run. Short-name rename destinations keep the
  exact D61/D63 logic (in place, destination-slot reuse, or free
  slot), and renaming a long-name node to an 8.3 name still
  drops its LFN sequence. Renaming onto an existing long name
  now replaces that node (previously `ENAMETOOLONG`).
- Everything is pre-validated before the first persistent
  change, as before: chains, LFN slots, replaced-directory
  emptiness, own-subtree, read-only policy, alias, and slot
  run/growth space. Failures leave the volume byte-identical.

## Limits (unchanged boundaries)

- Per-process cwd landed as D65 (see
  `LINUX-L3-D65-PER-PROCESS-CWD.md`). Directory-entry timestamps are not
  updated (the filesystem layer has no wall clock yet), so
  created entries carry zero timestamps. The Linux path layer
  caps a whole path at 512 bytes, so a maximum-length long name
  in a deep path can still be `ENAMETOOLONG` at that layer.
- Alias generation rescans the destination directory per `~n`
  candidate; directories are small in this slice and no attempt
  is made to match Windows' exact alias choices beyond the
  deterministic rule above (for example, there is no
  numeric-tail hash form for very long names).
- Descriptors are path-based in this slice, so a descriptor
  opened before a rename still resolves the old path afterwards
  (`ENOENT`, or a new node created at that path) rather than
  following the renamed node. Linux keeps the inode; inode-based
  open-file descriptions are a later gate.
- No journaling: a crash or I/O error mid-creation can leave
  orphaned LFN entries or clusters, and mid-rename a duplicate
  entry (possibly with a stale `..`), reclaimable by a
  filesystem check; published entries never expose stale data.
- The persistent root is FAT32 only, serialized for the BSP-only
  Ring-3 scheduler. SMP filesystem concurrency is not claimed.
  AERA is not a completed desktop OS or physical-PC certified,
  and FerriFirm does not yet hand off to the kernel (Limine
  remains the boot path).

## Host verification (2026-12-20)

- Kernel workspace: 144/144 host tests passed (ABI 6, kernel 96,
  linux-abi 9, QRE 33), including seven new in-memory-volume
  FAT32 tests: long-name create resolving by long name and alias
  (entry bytes/checksum, `getdents` long name, unlink removing
  the created sequence), alias collision incrementing `~1` →
  `~2` → `~4` past a pre-existing short file and past an
  existing long name equal to the candidate alias, long-name
  mkdir with files created inside via the long path (and rmdir
  removing the sequence), rename to long names same-directory
  (fresh run, source-sequence reuse, tail reuse with excess
  deletion) and across directories (file and directory, with
  `..` fix-up), rename replacing an LFN destination by tail
  reuse and by fresh run when the destination sequence is too
  short, directory growth for long names (one cluster, a
  trailing-terminator run spanning into the grown cluster, and
  two clusters for a 200-unit name) with `ENOSPC` growth failures
  byte-identical for create/mkdir/rename, and invalid long names
  rejected unchanged (illegal characters, control characters,
  reserved stems with long suffixes, trailing dot/space, past
  255 units) with non-ASCII, leading-dot, surrogate-pair, and
  maximum 255-unit names round-tripping. Six earlier tests that
  asserted the old 8.3-only rejection were updated to the new
  semantics, keeping genuinely-invalid cases covered.
- Galvin (3/3) and FerriFirm subcrates (51/51,
  `cargo +stable test --target x86_64-unknown-linux-gnu`) and
  the D56 consolidation verifier were re-run for D64 and pass.
- Bare-metal release build passed with the already-installed
  `nightly-2026-11-21` toolchain (`cargo +nightly-2026-11-21
  build --release -p aera-kernel --target x86_64-unknown-none
  --locked`, target directory outside the tree; 37 pre-existing
  warnings, the same count as D63). ISO and QEMU were not run:
  QEMU is not installed in this environment and no large
  toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should
verify, in one boot, with serial markers:

- [ ] `openat` with `O_CREAT|O_EXCL` creates a long-name file,
      writes it, and reads it back byte-exact by long name and by
      generated alias, including after a reboot (post-QEMU host
      disk verification of the LFN sequence, alias checksum, and
      both FAT copies on the mirrored volume).
- [ ] `mkdirat` a long-name directory, create and write a file
      inside it via the long path, `getdents64` shows long names,
      and `rmdir`/`unlinkat` remove them cleanly.
- [ ] `renameat2` a file and a directory to long names within
      and across directories; renaming onto an existing long
      name replaces it; `RENAME_NOREPLACE` onto a long name
      returns `EEXIST`, changing nothing.
- [ ] Invalid long names (illegal character, reserved stem such
      as `CON.longname`, trailing dot/space, past 255 units)
      return `EINVAL`/`ENAMETOOLONG`, changing nothing; a
      non-ASCII long name round-trips.
- [ ] A long name that fills the directory grows it, and both
      FAT copies agree afterwards on the mirrored volume.
- [ ] Inherited D53–D63 gates still pass in the same run.
