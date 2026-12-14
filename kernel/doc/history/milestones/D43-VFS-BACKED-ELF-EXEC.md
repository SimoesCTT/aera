# D43 — VFS-backed static ELF execution

Date: 2026-11-28

## Goal

Remove the embedded-only executable dependency from the L2-B `execve` child
path while retaining the existing static x86-64 ET_EXEC validation and fresh
address-space replacement semantics.

## Changes

- `kernel/src/elf.rs` resolves the ABI-visible `/bin/aera-l2b-child` path to
  `/L2BCHLD.ELF` on the persistent FAT32 VFS.
- The loader obtains metadata through `root_stat`, rejects non-files, empty
  files and images larger than 16 KiB, and reads the complete image through
  bounded `root_read` iterations.
- A single atomic guard serializes the fixed scratch image buffer. The buffer
  is released on every success/error return; loaded PT_LOAD bytes already live
  in the new address space before release.
- The existing ELF parser still enforces static ET_EXEC, x86-64, segment bounds,
  alignment, W^X and executable-entry validation. PT_INTERP/PT_DYNAMIC/ET_DYN
  remain unsupported in this increment.
- The host disk generator adds a 6 KiB ELF64 child image over FAT32 clusters
  6->7. The host verifier checks its ELF64 magic, directory metadata and FAT
  chain in addition to the L3-B persisted write payload.
- The L3-C build gate now requires an explicit VFS executable-load marker and
  reports combined L3-C + D43 acceptance only after all existing guest, process
  lifecycle, scheduler-fatal and host disk checks pass.

## Verification performed during authoring

- Python syntax and disk-image generation/verification are checked locally.
- The checked-in L2-B child machine-code fixture is used to build the disk ELF.
- Rust formatting, workspace tests, release compilation and QEMU are not run in
  this authoring environment; Fedora 45 host verification remains required.

## Acceptance criteria

Run `bash build-linux-l3-d.sh`. Require all existing L2-A/L2-B/L3-A/L3-B/L3-C
markers, the exact VFS executable-load marker, PID 14 exit/reap, no PCB/stack,
process or scheduler fatal marker, the host-side L3-B persistence check, and
host verification of `/L2BCHLD.ELF` plus its 6->7 FAT chain. Only then is D43
accepted.

## Limits

This increment is limited to static ET_EXEC files no larger than 16 KiB and the
current persistent FAT32 root. It does not implement PT_INTERP, ET_DYN, dynamic
relocations, shared libraries, file-backed mmap, general argv/envp, FAT32 file
growth or directory mutation. Filesystem access remains BSP-serialized.
