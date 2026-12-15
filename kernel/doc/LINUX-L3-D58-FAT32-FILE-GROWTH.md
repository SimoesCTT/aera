# Linux L3 D58 — FAT32 cluster allocation and file growth

D58 implements the roadmap item after D57's process-owned file/directory
handles: writes to an existing regular file on the persistent FAT32 root
can now extend the file. It is a host-tested source milestone. No QEMU
guest run, bare-metal build, or physical-PC acceptance is claimed for
D58; the acceptance checklist below is for a future guest fixture run.

## Implemented semantics

- A `write` that crosses EOF writes the full buffer (no truncation at
  the old size), allocating FAT clusters as needed. `O_APPEND` writes
  therefore extend the file, superseding the D57 limit where an append
  at EOF returned 0.
- An empty file (first cluster 0, size 0) gains its first cluster on
  its first extending write; the first-cluster field of its existing
  directory entry is published with the new size.
- A gap between the old EOF and the write offset reads back as zeroes.
  FAT has no sparse files, so the gap is allocated and explicitly
  zeroed, as is every freshly allocated cluster before it is linked
  into the chain: stale on-disk contents can never become readable
  through a grown file.
- Growth inside an already-allocated (preallocated) chain allocates
  nothing; only the size is republished.
- All-or-nothing against free space: if the volume cannot hold the new
  size, the write fails with `ENOSPC` before any persistent byte
  changes. A write whose end would pass the FAT32 size limit
  (4 GiB − 1) fails with `EFBIG`, also before any change. Read-only
  files still return `EROFS` and directories `EISDIR`.
- The whole existing chain is validated (bounds, bad/reserved entries,
  cycles, chain at least as long as the recorded size) before the
  first persistent write.
- FAT updates honour the boot sector: with mirroring enabled every FAT
  is updated; with mirroring disabled only the active FAT named in the
  extended flags is written. The reserved top nibble of each entry is
  preserved. After allocation, a signature-valid FSInfo sector has its
  free-cluster count marked unknown (`0xFFFFFFFF`) and its next-free
  hint updated, rather than leaving a stale count other systems might
  trust; FSInfo contents remain advisory.
- Ordering: new clusters are marked end-of-chain and zeroed, then
  linked; gap zeroes and data are written; the directory entry (size
  and first cluster) is published last. Until that final step the
  on-disk size still describes the old file, and a retry reuses the
  already-extended chain.

## Limits (unchanged boundaries)

- Still no directory mutation at D58: no `O_CREAT`/`O_TRUNC`, create,
  delete, rename, or mkdir. Growth only extends files that already
  exist. (D59 superseded the `O_CREAT`/`O_TRUNC` part — see
  `LINUX-L3-D59-CREATE-TRUNCATE.md`; unlink/rename/mkdir remain.)
  Directory-entry timestamps are not updated (the filesystem layer has
  no wall clock yet).
- No journaling: a crash or I/O error mid-growth can leave orphaned or
  preallocated clusters. They are reused by a later write or reclaimable
  by a filesystem check; the published size never exposes unwritten
  stale data.
- Allocation search uses an in-memory next-free hint with wrap-around;
  the free-space pre-check scans the active FAT. Both are bounded by
  the volume's cluster count.
- The persistent root is FAT32 only, serialized for the BSP-only Ring-3
  scheduler. SMP filesystem concurrency is not claimed.

## Host verification (2026-12-14)

- Kernel workspace: 110/110 host tests passed (ABI 6, kernel 62,
  linux-abi 9, QRE 33), including six new in-memory-volume FAT32 tests:
  append growth across clusters with mirrored-FAT and FSInfo checks,
  empty-file first-cluster allocation with zeroed sparse gap,
  `ENOSPC`/`EFBIG`/`EROFS`/`EISDIR` failures leaving the volume
  byte-identical, overwrite and preallocated-chain growth allocating
  nothing, subdirectory entry update, and non-mirrored volumes updating
  only the active FAT.
- Galvin and FerriFirm host tests and the D56 consolidation verifier
  were re-run for D58 (results in the daily checkpoint).
- Bare-metal build, ISO, and QEMU were not run: the
  `x86_64-unknown-none` target and QEMU are not installed in this
  environment and no large toolchain install was done.

## Future QEMU guest acceptance checklist

A Ring-3 fixture on the deterministic GPT/FAT32 test disk should verify,
in one boot, with serial markers:

- [ ] Append past EOF with `O_APPEND` extends the file; `fstat` size and
      `st_blocks` grow; contents read back byte-exact after close and
      reopen, and after a reboot (post-QEMU host disk verification).
- [ ] Writing an empty fixture file allocates its first cluster;
      seeking past EOF and writing leaves a zero-filled gap.
- [ ] Growth across a cluster boundary and across a FAT-sector
      boundary (entry index multiple of 128) keeps the chain valid.
- [ ] Filling the volume returns `ENOSPC` with the file size and prior
      contents unchanged.
- [ ] Both FAT copies agree after growth on the mirrored test volume.
- [ ] Inherited D53–D57 gates still pass in the same run.
