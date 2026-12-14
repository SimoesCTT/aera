# D39 — Linux ABI L3-B writable FAT32 acceptance

Date: 2026-11-28

## User-supplied Fedora 45 acceptance evidence

The user supplied the completed `bash build-linux-l3-b.sh` terminal output. It
reports:

- Workspace tests: ABI 6 passed, kernel 12 passed, Linux ABI 5 passed, QRE 33
  passed; no failures.
- Bare-metal x86_64 release kernel build completed.
- UEFI ISO reconstruction completed successfully.
- Four-vCPU QEMU ran with the generated GPT/FAT32 SATA data image.
- The host-side verifier ran after QEMU closed the disk image and printed:
  `[HOST-DISK] PASS: WRITE.TXT contains the fsync'd L3-B payload after QEMU shutdown.`
- The build wrapper printed `AERA Linux ABI L3-B ACCEPTED in QEMU.`

D39 is accepted for its implemented scope: persistent FAT32 root, read-only and
writable open modes, bounded in-place writes, AHCI cache flush, `lseek`, `dup`
with shared offsets, close/reopen persistence, descriptor-rights checks, and
post-shutdown disk-image verification.

## Limits retained

Writes remain bounded to the existing file size. FAT cluster allocation/file
growth, `O_CREAT`, `O_TRUNC`, append, directory mutation, `newfstatat`,
`readlink`, file-backed mappings and dynamic ELF loading are not part of D39.
Filesystem dispatch remains BSP-serialized.

## Separate scheduler observation

The previously supplied L3-B serial log showed a scheduler timer-preemption
fatal after the L3-B process had completed and been reaped:

```text
[SCHED] FATAL: timer preemption failed: Process ID zero is reserved for the kernel context
```

The D39 filesystem markers and host disk-image verifier passed, but this
separate scheduler failure is not fixed or certified by D39. It remains an
open kernel issue and should be tracked independently.
