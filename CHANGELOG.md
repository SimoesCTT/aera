# Changelog

## Unreleased

### Added

- D59 first directory-mutation slice: `O_CREAT` (with `O_EXCL`) creates
  regular files in existing directories (FAT 8.3 entries, deleted-slot
  reuse, terminator re-termination, full-directory cluster growth) and
  `O_TRUNC` truncates existing regular files, freeing their cluster
  chains. Host-tested (kernel workspace 115/115); no QEMU run claimed.
  See `kernel/doc/LINUX-L3-D59-CREATE-TRUNCATE.md`.
- D58 FAT32 cluster allocation and file growth: writes crossing EOF extend
  existing regular files (`O_APPEND` grows files), empty files gain a first
  cluster, sparse gaps are zero-filled, growth is all-or-nothing against
  free space (`ENOSPC`/`EFBIG` before any change), FAT mirroring/FSInfo
  handling is honoured, and the directory entry is published last.
  Host-tested (kernel workspace 110/110); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D58-FAT32-FILE-GROWTH.md`.
- D57 process-owned file and directory handles: directory descriptors with
  `getdents64`, directory-relative `openat`/`newfstatat`, `AT_EMPTY_PATH`,
  `fstat`, `dup2`/`dup3`, `fcntl` descriptor/status flags,
  `O_APPEND`/`O_CLOEXEC`/`O_NONBLOCK`/`O_DIRECTORY`/`O_LARGEFILE`,
  exec-time CLOEXEC closing, and VFS directory-entry inodes. Host-tested
  (kernel workspace 104/104); no QEMU run claimed. See
  `kernel/doc/LINUX-L3-D57-PROCESS-FILE-HANDLES.md`.

- First public AERA OS source release, consolidating the D56 kernel workspace,
  FerriFirm firmware, Galvin package-management components, QRE, project
  documentation, evidence, and artwork.
- AERA OS Source-Available Licence 1.0 and plain-language licensing summary.
- Repository banner, contribution guide, security policy, and issue templates.

### Fixed

- Galvin now maps only current AERA `CapRights` bits into
  `aera_cap_rights`; extended Galvin capability bits no longer leak into the
  kernel rights field.
- Galvin installer rejects undefined capability bits before policy, signature,
  or kernel-bridge processing.

### Verification

- Kernel workspace: 98 host tests passed.
- Galvin workspace: 3 host tests passed.
- FerriFirm host subcrates: 51 tests passed.
- D56 consolidation verifier passed.
- D57: kernel workspace 104/104 host tests; Galvin 3/3; FerriFirm subcrates
  51/51; D56 verifier passed. Bare-metal/QEMU not run for D57.
- D58: kernel workspace 110/110 host tests (six new FAT32 growth tests);
  Galvin/FerriFirm/D56 verifier re-run recorded in the daily checkpoint.
  Bare-metal/QEMU not run for D58.
