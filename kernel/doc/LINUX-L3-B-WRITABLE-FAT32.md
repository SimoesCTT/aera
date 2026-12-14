# AERA Linux ABI L3-B — bounded writable FAT32 descriptors

## Goal

Extend the accepted L3-A persistent FAT32 root and process-owned Linux file
handles with safe, persistent writes to existing regular files. This is AERA's
native Rust VFS/FAT32 implementation exposed through the Linux x86-64 syscall
adapter; it is not a Linux kernel or a second filesystem stack.

## Implemented in this source milestone

1. `BlockDevice` now has sector-write and flush operations. Read-only devices
   retain a failing default write operation.
2. AHCI implements one-sector `WRITE DMA EXT` transfers using its existing
   bounce buffer, sets the AHCI command-header write-direction bit, and exposes
   `FLUSH CACHE EXT` for `fsync`.
3. FAT32 performs checked read-modify-write sector updates for regular files.
   It rejects directories, read-only directory entries, invalid cluster chains,
   and out-of-volume LBAs. Writes are shortened at the existing EOF; no file
   size or FAT allocation metadata is changed.
4. `openat(AT_FDCWD, path, flags)` accepts `O_RDONLY`, `O_WRONLY`, and `O_RDWR`
   for existing regular files. Writable opens are rejected for FAT read-only
   entries. Unsupported flags, create/truncate modes, and non-`AT_FDCWD`
   directory handles remain unsupported.
5. Linux `write`, `lseek`, `dup`, and `fsync` are implemented for process-owned
   regular-file descriptors. Duplicated descriptors receive separate
   holder-bound capability handles for the same file object and share one
   open-file offset. Reads/writes/seeks synchronize that shared offset.
6. Every file operation validates the calling PID, file object identity, and
   required READ/WRITE capability rights. Closing one duplicated descriptor
   releases only that descriptor's capability.
7. The Ring-3 regression first reruns the exact L3-A `/AERA.TXT` read/close
   check. It then writes a fixed-size test file, flushes it, seeks, duplicates
   the descriptor, checks shared-offset EOF behavior, closes and reopens the
   file, verifies the persisted contents, and confirms that a read-only or
   closed descriptor cannot be used. L2-A, L2-B and L3-A smoke markers remain
   required by the build gate.

## Deliberate limits

- Writes are limited to bytes already inside an existing file's current size.
  A write at or beyond EOF returns zero; partial writes at EOF are shortened.
- No cluster-chain extension/allocation, file growth, `O_CREAT`, `O_TRUNC`,
  append mode, directory-entry creation/deletion/rename, or metadata-size
  updates are implemented yet.
- Only `AT_FDCWD` is accepted; cwd and directory descriptors are not present.
- No `fstat`, `newfstatat`, `readlink`, directory iteration through Linux
  descriptors, file-backed `mmap`, VFS-backed `execve`, ELF interpreter,
  shared-library loader, or glibc support is added by this milestone.
- The persistent root mount remains FAT32 on the discovered AHCI SATA disk.
  Filesystem access remains serialized for the BSP-only Ring-3 scheduler; this
  is not an SMP filesystem locking design.
- The build creates a separate `aera-linux-l3-b-data.img` fixture and does not
  overwrite the previously accepted L3-A disk image.

## Fedora 45 verification

From the extracted project root:

```bash
bash build-linux-l3-b.sh
```

The script checks the checked-in Ring-3 assembly fixture, runs formatting and
all workspace tests, builds the bare-metal kernel, rebuilds the UEFI ISO, and
boots four-vCPU QEMU with a generated 512 MiB GPT/FAT32 SATA disk. It requires
these serial markers:

```text
[LINUX-VFS] PASS: Persistent FAT32 root mounted; filesystem ownership retained beyond boot probe.
AERA Linux ABI L3-A: openat/read/close PASS
AERA Linux ABI L3-B: write/fsync/lseek/dup PASS
```

After QEMU exits, the script also parses the GPT/FAT32 image and verifies the
exact `WRITE.TXT` payload directly from the disk image. The script's final
`AERA Linux ABI L3-B ACCEPTED in QEMU.` line is the host-side acceptance gate.
A source package or successful compilation alone is not QEMU acceptance. The current package is source work only until the user runs that
gate on Fedora 45 and supplies its output/logs.

## D39 source-package correction

The initial D39 archive omitted the `data_transfer` and `write_transfer`
parameters from `AhciDisk::issue` even though its command-header setup and all
four call sites used them. The corrected source now declares both parameters,
so the AHCI command-header transfer-direction and PRDT-length logic has a
consistent function contract. This is a source correction only; it does not
constitute a Rust build or QEMU acceptance result.

## D39 acceptance record (2026-11-28)

The user supplied the completed Fedora 45 `build-linux-l3-b.sh` output: 56
workspace tests passed (6 ABI, 12 kernel, 5 Linux ABI, 33 QRE), the release
kernel and UEFI ISO built, QEMU reached the required guest markers, the
post-shutdown host disk verifier confirmed the persisted `WRITE.TXT` payload,
and the script printed `AERA Linux ABI L3-B ACCEPTED in QEMU.` D39 is accepted
for the bounded-write scope above. A separate scheduler timer-preemption fatal
was visible in the prior serial log after the L3-B process exited; it remains
an open scheduler issue and is not claimed fixed by D39.
